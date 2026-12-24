-- with_worlds! supplies the selected public Space profile and configuration.
, filters AS NOT MATERIALIZED (
    SELECT $1::text AS kind, $2::text AS world, $3::text[] AS genres, $4::text[] AS languages,
           $5::text AS author, $6::text AS speaker, $7::text AS lane, $8::text AS since, $9::text AS until,
           $10::boolean AS archived, $11::boolean AS spoilers, $12::text[] AS terms, $13::text AS sort
), scenes AS (
    SELECT s.uri, s.rkey AS scene, s.world_did AS world, w.display_name AS world_name,
           s.record->>'title' AS title, s.opened_by,
           CASE WHEN jsonb_typeof(s.record->'location') = 'string'
                 AND s.record->>'location' ~ '^[234567abcdefghij][234567abcdefghijklmnopqrstuvwxyz]{12}$'
                THEN s.record->>'location' END AS location,
           s.record->>'createdAt' AS created_at, s.record->>'state' = 'closed' AS archived,
           w.config->>'language' AS language
    FROM projection.scenes s JOIN worlds w ON w.did = s.world_did CROSS JOIN filters f
    WHERE NOT w.restricted AND (f.world IS NULL OR w.did = f.world OR lower(w.handle) = lower(f.world))
      AND (f.genres IS NULL OR lower(w.config->>'genre') = ANY(f.genres))
      AND s.record->>'$type' = 'at.motet.pilot.scene' AND NOT (s.record ? 'labels')
      AND jsonb_typeof(s.record->'title') = 'string' AND octet_length(s.record->>'title') BETWEEN 1 AND 1200
      AND s.record->>'state' IN ('planned', 'open', 'closed')
      AND (f.archived OR s.record->>'state' <> 'closed')
), cards AS NOT MATERIALIZED (
    SELECT r.uri, r.did, r.record->>'name' AS title, r.record->>'createdAt' AS created_at,
           CASE WHEN jsonb_typeof(r.record->'summary') = 'string' AND octet_length(r.record->>'summary') <= 8192
                THEN r.record->>'summary' END AS body
    FROM projection.records r
    WHERE r.collection = 'at.motet.pilot.character' AND r.record->>'$type' = r.collection AND r.cid IS NOT NULL
      AND NOT (r.record ? 'labels')
      AND r.rkey ~ '^[234567abcdefghij][234567abcdefghijklmnopqrstuvwxyz]{12}$'
      AND jsonb_typeof(r.record->'name') = 'string' AND octet_length(r.record->>'name') BETWEEN 1 AND 640
      AND r.record->>'name' !~ '[[:cntrl:]]'
), people AS (
    SELECT r.uri, r.did, r.record->>'createdAt' AS created_at,
           CASE WHEN jsonb_typeof(r.record->'displayName') = 'string'
                 AND octet_length(r.record->>'displayName') BETWEEN 1 AND 640 THEN r.record->>'displayName'
                ELSE coalesce(nullif(a.handle, 'handle.invalid'), r.did) END AS title,
           CASE WHEN jsonb_typeof(r.record->'description') = 'string' AND octet_length(r.record->>'description') <= 3000
                THEN r.record->>'description' END AS body
    FROM projection.records r LEFT JOIN projection.accounts a USING (did)
    WHERE r.collection = 'at.motet.pilot.profile' AND r.record->>'$type' = r.collection
      AND r.rkey = 'self' AND r.cid IS NOT NULL AND NOT (r.record ? 'labels')
), posts AS NOT MATERIALIZED (
    -- Never infer an author's participation from a cast, current post or old admission.
    SELECT p.post_uri, p.admission_uri, p.epoch, p.place_seq, p.author, p.record->>'createdAt' AS created_at,
           p.record->>'body' AS body, s.world, s.world_name, s.title, s.scene, s.archived,
           CASE p.record->>'register' WHEN 'in-character' THEN 'ic' WHEN 'out-of-character' THEN 'ooc' END AS lane,
           c.uri AS card, c.title AS speaker, p.record ? 'labels' AS labeled
    FROM projection.admitted_posts p
    JOIN scenes s ON s.world = p.world_did AND s.scene = p.scene
    JOIN projection.records d ON d.uri = p.admission_uri AND d.cid = p.admission_cid
        AND d.record->>'$type' = d.collection AND NOT p.withheld
    LEFT JOIN projection.accounts a ON a.did = p.author
    LEFT JOIN cards c ON c.uri = p.record->>'character' AND c.did = p.author
      AND p.record->>'register' = 'in-character'
    CROSS JOIN filters f
    WHERE a.active IS DISTINCT FROM false AND p.record->>'$type' = 'at.motet.pilot.post'
      AND jsonb_typeof(p.record->'body') = 'string' AND octet_length(p.record->>'body') BETWEEN 1 AND 65536
      AND p.record->>'register' IN ('in-character', 'out-of-character')
      -- A spoiler opt-in is not consent to other warnings. Compare the whole
      -- value so hidden, mixed, malformed or unknown labels cannot match.
      AND (NOT (p.record ? 'labels') OR (f.spoilers AND p.record->'labels' IN (
          '{"values":[{"val":"spoiler"}]}'::jsonb,
          '{"$type":"com.atproto.label.defs#selfLabels","values":[{"val":"spoiler"}]}'::jsonb
      )))
      AND (f.speaker IS NULL OR strpos(lower(c.title), lower(f.speaker)) > 0)
      AND (f.lane IS NULL OR p.record->>'register' =
          CASE f.lane WHEN 'ic' THEN 'in-character' ELSE 'out-of-character' END)
      AND (f.languages IS NULL OR lower(coalesce(p.record->>'lang', s.language)) = ANY(f.languages))
), documents AS (
    SELECT p.post_uri AS uri, p.title, p.body, p.world, p.world_name, p.scene, p.author,
           p.speaker, p.lane, p.archived, p.created_at, p.admission_uri AS placement, p.epoch, p.place_seq, p.labeled
    FROM posts p CROSS JOIN filters f WHERE f.kind = 'posts'
    UNION ALL
    SELECT s.uri, s.title, place.name, s.world, s.world_name, s.scene, s.opened_by,
           NULL, NULL, s.archived, s.created_at, NULL, NULL, NULL, NULL
    FROM scenes s JOIN worlds w ON w.did = s.world CROSS JOIN filters f
    -- The ID means nothing to readers. Use the name from the current settings.
    -- Strict, silent matching treats a list of the wrong type as empty.
    LEFT JOIN LATERAL (
        SELECT min(entry->>'name') AS name
        FROM jsonb_path_query(w.config, 'strict $.locations[*] ? (@.id == $id)',
                              jsonb_build_object('id', s.location), true) entry
        HAVING count(*) = 1 AND bool_and(
            entry - ARRAY['id','name','description','archived'] = '{}'::jsonb
            AND jsonb_typeof(entry->'name') = 'string' AND octet_length(entry->>'name') BETWEEN 1 AND 160
            AND entry->>'name' !~ '[[:cntrl:]]|^\s|\s$'
        )
    ) place ON s.location IS NOT NULL
    WHERE f.kind = 'scenes' AND (f.languages IS NULL OR lower(s.language) = ANY(f.languages))
      AND ((f.lane IS NULL AND f.speaker IS NULL) OR EXISTS (
          SELECT FROM posts p WHERE p.world = s.world AND p.scene = s.scene
      ))
    UNION ALL
    -- Search public titles only. Body snippets would unfold spoilers.
    SELECT p.uri, p.title, NULL, p.did, w.display_name, NULL, p.did,
           NULL, NULL, NULL, p.updated_at, NULL, NULL, NULL, NULL
    FROM lore p JOIN public_lore w ON w.did = p.did CROSS JOIN filters f
    WHERE f.kind = 'lore' AND f.lane IS NULL AND f.speaker IS NULL
      AND (f.world IS NULL OR w.did = f.world OR lower(w.handle) = lower(f.world))
      AND (f.genres IS NULL OR lower(w.config->>'genre') = ANY(f.genres))
      AND (f.languages IS NULL OR lower(w.config->>'language') = ANY(f.languages))
    UNION ALL
    SELECT r.uri, r.title, r.body, NULL, NULL, NULL, r.did, NULL, NULL, NULL, r.created_at, NULL, NULL, NULL, NULL
    FROM (
        SELECT 'characters' AS kind, uri, did, title, body, created_at FROM cards
        UNION ALL
        SELECT 'people', uri, did, title, body, created_at FROM people
    ) r LEFT JOIN projection.accounts a USING (did) CROSS JOIN filters f
    WHERE r.kind = f.kind AND a.active IS DISTINCT FROM false
      AND ((f.world IS NULL AND f.genres IS NULL AND f.languages IS NULL AND f.lane IS NULL AND f.speaker IS NULL)
           OR CASE f.kind WHEN 'people' THEN r.did ELSE r.uri END IN (
               SELECT CASE scope.kind WHEN 'people' THEN p.author ELSE p.card END
               FROM posts p CROSS JOIN filters scope
           ))
), matches AS (
    SELECT d.*, a.handle AS author_handle,
           strpos(lower(d.body), lower(f.terms[1])) AS pos,
           CASE WHEN lower(d.title) = lower(f.terms[1]) THEN 0
                WHEN strpos(lower(d.title), lower(f.terms[1])) > 0 THEN 1 ELSE 2 END AS priority
    FROM documents d LEFT JOIN projection.accounts a ON a.did = d.author AND a.active AND a.handle <> 'handle.invalid'
    CROSS JOIN filters f
    WHERE (f.author IS NULL OR d.author = f.author OR lower(a.handle) = lower(f.author))
      AND (f.since IS NULL OR left(d.created_at, 10) >= f.since)
      AND (f.until IS NULL OR left(d.created_at, 10) <= f.until)
      AND octet_length(d.created_at) <= 64
      AND d.created_at ~ '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$'
      AND pg_input_is_valid(d.created_at, 'timestamptz')
      AND octet_length(d.title) <= 2048 AND d.title !~ '[[:cntrl:]]'
      AND NOT EXISTS (
          SELECT FROM unnest(f.terms) term
          WHERE strpos(lower(concat_ws(chr(10), d.title, d.body, d.speaker,
                CASE WHEN f.kind = 'people' THEN '@' || a.handle END)), lower(term)) = 0
      )
)
SELECT jsonb_strip_nulls(jsonb_build_object(
    'uri', m.uri, 'title', m.title, 'snippet', substr(m.body, greatest(1, m.pos - 80), 240),
    'world', m.world, 'worldName', m.world_name, 'scene', m.scene, 'archived', m.archived,
    'author', m.author, 'authorHandle', m.author_handle, 'characterName', m.speaker,
    'createdAt', m.created_at, 'lane', m.lane, 'labeled', m.labeled,
    'place', CASE WHEN m.epoch IS NOT NULL THEN jsonb_build_object('epoch', m.epoch, 'seq', m.place_seq) END
)) FROM matches m CROSS JOIN filters f
ORDER BY CASE WHEN f.sort = 'relevance' THEN m.priority END,
         CASE WHEN f.sort = 'oldest' THEN m.created_at::timestamptz END,
         m.created_at::timestamptz DESC, m.uri COLLATE "C", m.placement COLLATE "C"
LIMIT $14 OFFSET $15
