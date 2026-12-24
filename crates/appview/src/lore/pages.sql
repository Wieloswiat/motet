-- Both title search and getLore require a live public profile. In particular,
-- a declaration, a scene, or an archived version cannot open the directory.
, public_lore AS (
    SELECT * FROM lore_scope
    WHERE NOT restricted AND btrim(display_name) <> '' AND display_name !~ '[[:cntrl:]]'
), lore AS (
    WITH RECURSIVE candidates AS (
        SELECT r.uri, r.did, r.rkey, r.cid, r.record->>'updatedAt' AS updated_at,
               r.record#>>'{content,parent}' AS parent, r.record#>>'{content,title}' AS title
        FROM projection.records r JOIN public_lore w ON w.did = r.did
        WHERE r.collection = 'at.motet.pilot.page' AND r.record->>'$type' = r.collection
          AND r.cid IS NOT NULL AND r.rkey ~ '^[234567ab][2-7a-z]{12}$'
          AND octet_length(r.record::text) <= 65536
          AND CASE WHEN jsonb_typeof(r.record) = 'object'
                   THEN r.record - ARRAY['$type','content','revision','updatedAt'] = '{}'::jsonb END
          AND CASE WHEN jsonb_typeof(r.record->'content') = 'object'
                   THEN (r.record->'content') - ARRAY['title','parent','links','body','info'] = '{}'::jsonb END
          AND r.record->>'revision' ~ '^[234567ab][2-7a-z]{12}$'
          AND jsonb_typeof(r.record#>'{content,title}') = 'string'
          AND octet_length(r.record#>>'{content,title}') BETWEEN 1 AND 360
          AND r.record#>>'{content,title}' !~ '[[:cntrl:]]'
          AND jsonb_typeof(r.record#>'{content,body}') = 'string'
          AND octet_length(r.record#>>'{content,body}') <= 16384
          AND CASE WHEN jsonb_typeof(r.record#>'{content,links}') = 'array' THEN
              jsonb_array_length(r.record#>'{content,links}') <= 16 AND NOT EXISTS (
                  SELECT FROM jsonb_array_elements(r.record#>'{content,links}') link
                  WHERE jsonb_typeof(link) <> 'string' OR link#>>'{}' !~ '^[234567ab][2-7a-z]{12}$'
              ) END
          AND CASE WHEN jsonb_typeof(r.record#>'{content,info}') = 'array' THEN
              jsonb_array_length(r.record#>'{content,info}') <= 8 AND NOT EXISTS (
                  SELECT FROM jsonb_array_elements(r.record#>'{content,info}') fact
                  WHERE CASE WHEN jsonb_typeof(fact) = 'object' THEN
                      fact - ARRAY['label','value'] <> '{}'::jsonb
                      OR jsonb_typeof(fact->'label') IS DISTINCT FROM 'string'
                      OR jsonb_typeof(fact->'value') IS DISTINCT FROM 'string'
                      OR octet_length(fact->>'label') NOT BETWEEN 1 AND 120
                      OR octet_length(fact->>'value') NOT BETWEEN 1 AND 360
                  ELSE true END
              ) END
          AND (r.record#>'{content,parent}' IS NULL OR jsonb_typeof(r.record#>'{content,parent}') = 'string')
    ), tree AS (
        -- Grow out from roots. No root reaches an orphan, a cycle, or a child
        -- of a page hidden by a label. A child has at most one parent.
        SELECT did, rkey, 1 AS depth FROM candidates WHERE parent IS NULL
        UNION ALL
        SELECT c.did, c.rkey, t.depth + 1 FROM candidates c
        JOIN tree t ON t.did = c.did AND t.rkey = c.parent WHERE depth < 256
    )
    SELECT c.* FROM candidates c JOIN tree USING (did, rkey)
)
