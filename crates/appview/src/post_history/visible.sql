-- candidates includes the source, the current target and each intervening
-- decision. A denied step must stay in the walk and invalidate its suffix.
, safety AS MATERIALIZED (
    SELECT revision, blocked, muted, ARRAY(
        SELECT lower(normalize(word, NFC) COLLATE pg_unicode_fast) FROM unnest(words) word
    ) AS words FROM service.moderation_safety WHERE actor = $1
), checked AS MATERIALIZED (
    SELECT c.*, safety.revision, p.record#>>'{npc,author}' AS npc_author, (
        c.linked AND c.epoch <= 9007199254740991 AND c.place_seq <= 9007199254740991
        AND d.record->>'$type' = 'at.motet.pilot.admission' AND NOT (d.record ? 'labels')
        AND p.record->>'$type' = 'at.motet.pilot.post' AND NOT (p.record ? 'labels')
        AND p.author = c.author AND p.record->'world' = to_jsonb($2::text) AND p.record->'scene' = to_jsonb($3::text)
        AND p.record->>'register' IN ('in-character', 'out-of-character')
        AND CASE WHEN jsonb_typeof(p.record->'images') = 'array' THEN jsonb_array_length(p.record->'images') BETWEEN 1 AND 4
                 ELSE NOT (p.record ? 'images') END
        AND jsonb_typeof(p.record->'body') = 'string' AND octet_length(p.record->>'body') BETWEEN 1 AND 65536
        AND NOT EXISTS (
            SELECT FROM projection.closings x WHERE x.world_did = $2 AND x.scene = $3
              AND x.admission_uri = c.uri AND x.admission_cid = c.cid
              AND x.post_uri = c.post_uri AND x.post_cid = c.post_cid
              AND x.place->'epoch' = to_jsonb(c.epoch) AND x.place->'seq' = to_jsonb(c.place_seq)
        )
        AND NOT EXISTS (SELECT FROM projection.accounts WHERE did IN (c.author, p.record#>>'{npc,author}') AND NOT active)
        AND (c.author = ANY(safety.blocked) OR c.author = ANY(safety.muted)
            OR p.record#>>'{npc,author}' = ANY(safety.blocked) OR p.record#>>'{npc,author}' = ANY(safety.muted)) IS NOT TRUE
        AND NOT EXISTS (SELECT FROM service.moderation_safety
                        WHERE actor IN (c.author, p.record#>>'{npc,author}') AND $1 = ANY(blocked))
        AND NOT EXISTS (
            SELECT FROM unnest(safety.words) word
            WHERE strpos(folded.body, word) > 0 OR strpos(folded.title, word) > 0 OR strpos(folded.npc, word) > 0
               OR EXISTS (SELECT FROM unnest(folded.descriptions) alt WHERE strpos(alt, word) > 0)
        )
    ) IS TRUE AS allowed
    FROM candidates c
    JOIN projection.scenes s ON s.world_did = $2 AND s.rkey = $3
    LEFT JOIN projection.records d ON d.uri = c.uri AND d.cid = c.cid
    LEFT JOIN readable_versions p ON p.uri = c.post_uri AND p.cid = c.post_cid
    LEFT JOIN safety ON true
    LEFT JOIN LATERAL (
        SELECT lower(normalize(p.record->>'body', NFC) COLLATE pg_unicode_fast) AS body,
               lower(normalize(s.record->>'title', NFC) COLLATE pg_unicode_fast) AS title,
               lower(normalize(p.record#>>'{npc,name}', NFC) COLLATE pg_unicode_fast) AS npc,
               ARRAY(SELECT lower(normalize(image->>'alt', NFC) COLLATE pg_unicode_fast)
                     FROM jsonb_array_elements(CASE WHEN jsonb_typeof(p.record->'images') = 'array'
                                                   THEN p.record->'images' END) image LIMIT 4) AS descriptions
        WHERE cardinality(safety.words) > 0 OFFSET 0
    ) folded ON true
    WHERE s.record->>'$type' = 'at.motet.pilot.scene' AND NOT (s.record ? 'labels')
      AND s.record->>'state' IN ('planned', 'open', 'closed')
      AND jsonb_typeof(s.record->'title') = 'string' AND octet_length(s.record->>'title') BETWEEN 1 AND 1200
      AND NOT EXISTS (SELECT FROM projection.accounts WHERE did IN ($1, $2) AND NOT active)
      AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $2 AND reads_restricted)
      AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = $2 AND $1 = ANY(blocked))
      AND ($2 = ANY(safety.blocked) OR $2 = ANY(safety.muted)) IS NOT TRUE
)
SELECT p.record, c.*,
       EXISTS (SELECT FROM checked n WHERE n.step = c.step + 1 AND n.allowed) AS more,
       ARRAY(SELECT author FROM checked UNION SELECT npc_author FROM checked WHERE npc_author IS NOT NULL) AS authors,
       m.archive_seq, m.tableoid::bigint AS projection_id,
       (SELECT epoch FROM service.public_read_epoch) AS read_epoch
FROM checked c JOIN projection.posts p ON p.uri = c.post_uri AND p.cid = c.post_cid
CROSS JOIN projection.meta m
WHERE c.chosen AND NOT EXISTS (SELECT FROM checked n WHERE n.step <= c.step AND NOT n.allowed)
