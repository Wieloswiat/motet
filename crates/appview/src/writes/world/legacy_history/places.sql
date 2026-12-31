, page AS MATERIALIZED (
    SELECT p.epoch, p.place_seq, p.author, p.post_cid, p.record, p.admission_cid, a.record AS admission
    FROM visible_posts p
    JOIN projection.record_versions a ON a.uri = p.admission_uri AND a.cid = p.admission_cid
    WHERE p.world_did = $2 AND p.scene = $3 AND p.intact AND p.epoch <= 4294967295
      AND (p.epoch, p.place_seq) > ($4, $5)
    ORDER BY p.epoch, p.place_seq LIMIT $6
)
-- Keep the place when a reader filter hides the prose. An image is never
-- returned, but its description can still cause the post to be withheld.
SELECT p.*, (
    (p.author = ANY(safety.blocked) OR p.author = ANY(safety.muted)) IS NOT TRUE
    AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = p.author AND $1 = ANY(blocked))
    AND NOT EXISTS (
        SELECT FROM unnest(safety.words) word
        WHERE strpos(folded.body, word) > 0
           OR EXISTS (SELECT FROM unnest(folded.descriptions) alt WHERE strpos(alt, word) > 0)
    )
) AS allowed
FROM page p LEFT JOIN safety ON true
LEFT JOIN LATERAL (
    SELECT lower(normalize(p.record->>'body', NFC) COLLATE pg_unicode_fast) AS body,
           ARRAY(SELECT lower(normalize(image->>'alt', NFC) COLLATE pg_unicode_fast)
                 FROM jsonb_array_elements(p.record->'images') image) AS descriptions
    WHERE cardinality(safety.words) > 0 OFFSET 0
) folded ON true
ORDER BY p.epoch, p.place_seq
