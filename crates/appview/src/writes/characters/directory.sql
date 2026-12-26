-- Scope the shared visibility check before reusing it for posts and listings.
, public_world AS (
    SELECT did FROM worlds WHERE did = $1 AND NOT restricted
), pins AS (
    -- Two placements of one pin are still one post. Keep its last visible place.
    SELECT DISTINCT ON (p.post_uri, p.post_cid)
           p.author, p.record->>'character' AS uri, p.scene, p.epoch, p.place_seq,
           (p.record->>'createdAt')::timestamptz AS played_at
    FROM projection.admitted_posts p
    JOIN public_world w ON w.did = p.world_did
    JOIN projection.scenes s ON s.world_did = w.did AND s.rkey = p.scene
    JOIN projection.records d ON d.uri = p.admission_uri AND d.cid = p.admission_cid
    WHERE p.world_did = $1 AND ($2::text IS NULL OR p.author = $2)
      AND ($3::text IS NULL OR p.record->>'character' = $3)
      AND d.record->>'$type' = d.collection AND NOT p.withheld
      AND s.record->>'$type' = 'at.motet.pilot.scene' AND NOT (s.record ? 'labels')
      AND s.record->>'state' IN ('planned', 'open', 'closed')
      AND jsonb_typeof(s.record->'title') = 'string' AND octet_length(s.record->>'title') BETWEEN 1 AND 1200
      AND s.record->>'title' !~ '[[:cntrl:]]'
      AND s.rkey ~ '^[A-Za-z0-9._~:-]+$' AND s.rkey NOT IN ('.', '..')
      AND octet_length(s.rkey) <= 512
      AND p.record->>'$type' = 'at.motet.pilot.post' AND NOT (p.record ? 'labels')
      AND p.record->>'register' = 'in-character' AND jsonb_typeof(p.record->'character') = 'string'
      AND jsonb_typeof(p.record->'body') = 'string' AND octet_length(p.record->>'body') BETWEEN 1 AND 65536
      AND octet_length(p.record->>'createdAt') <= 64
      AND p.record->>'createdAt' ~ '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$'
      AND pg_input_is_valid(p.record->>'createdAt', 'timestamptz')
    ORDER BY p.post_uri, p.post_cid, p.epoch DESC, p.place_seq DESC
), usage AS (
    SELECT author, uri, count(*) AS posts, count(DISTINCT scene) AS scene_count,
           min(played_at) AS first_at, max(played_at) AS last_at
    FROM pins GROUP BY author, uri
), listings AS (
    SELECT l.record->>'author' AS author, l.cid AS listing_cid, l.record AS listing,
           'at://' || (l.record->>'author') || '/at.motet.pilot.character/' || (l.record->>'rkey') AS uri
    FROM projection.records l
    JOIN public_world w ON w.did = l.did
    WHERE l.did = $1 AND l.collection = 'at.motet.pilot.worldCharacter' AND l.cid IS NOT NULL
      AND l.record->>'$type' = l.collection AND NOT (l.record ? 'labels')
      AND jsonb_typeof(l.record->'author') = 'string' AND jsonb_typeof(l.record->'rkey') = 'string'
      AND l.record->>'author' <> l.did AND octet_length(l.rkey) <= 512 AND l.rkey ~ '^[A-Za-z0-9._~:-]+$'
      AND l.rkey = (l.record->>'author') || '.' || (l.record->>'rkey')
      AND ($2 IS NULL OR l.record->>'author' = $2)
), directory AS (
    SELECT author, uri, listing_cid, listing, coalesce(posts, 0) AS posts,
           coalesce(scene_count, 0) AS scene_count, first_at, last_at
    FROM usage FULL JOIN listings USING (author, uri)
    WHERE $3 IS NULL OR uri = $3
), appearances AS (
    -- Only a detail request selects one URI. Link to its last admitted place in each scene.
    SELECT DISTINCT ON (scene) scene, epoch, place_seq, count(*) OVER part AS posts,
           max(played_at) OVER part AS last_at
    FROM pins WHERE $3 IS NOT NULL
    WINDOW part AS (PARTITION BY scene)
    ORDER BY scene, epoch DESC, place_seq DESC
), scene_page AS (
    SELECT a.*, s.record->>'title' AS title,
           CASE WHEN jsonb_typeof(s.record->'location') = 'string' AND octet_length(s.record->>'location') <= 512
                THEN s.record->>'location' END AS location
    FROM appearances a JOIN projection.scenes s ON s.world_did = $1 AND s.rkey = a.scene
    ORDER BY a.last_at DESC, a.scene COLLATE "C" LIMIT $5 OFFSET $6
)
SELECT u.*, c.cid, c.record AS value, a.handle,
       CASE WHEN jsonb_typeof(f.record->'displayName') = 'string'
                  AND octet_length(f.record->>'displayName') BETWEEN 1 AND 640
            THEN f.record->>'displayName' END AS display_name,
       (SELECT jsonb_agg(jsonb_build_object(
           'scene', scene, 'title', title, 'location', location, 'posts', posts, 'lastAt', last_at,
           'place', jsonb_build_object('epoch', epoch, 'seq', place_seq)
       ) ORDER BY last_at DESC, scene COLLATE "C") FROM scene_page) AS scenes
FROM directory u
JOIN projection.records c ON c.uri = u.uri AND c.did = u.author AND c.cid IS NOT NULL
    AND c.collection = 'at.motet.pilot.character' AND c.record->>'$type' = c.collection
    AND NOT (c.record ? 'labels') AND c.rkey ~ '^[234567abcdefghij][234567abcdefghijklmnopqrstuvwxyz]{12}$'
    AND jsonb_typeof(c.record->'name') = 'string' AND octet_length(c.record->>'name') BETWEEN 1 AND 640
    AND c.record->>'name' !~ '[[:cntrl:]]'
LEFT JOIN projection.accounts a ON a.did = u.author
LEFT JOIN projection.records f ON f.uri = 'at://' || u.author || '/at.motet.pilot.profile/self'
    AND f.cid IS NOT NULL AND f.record->>'$type' = 'at.motet.pilot.profile' AND NOT (f.record ? 'labels')
WHERE a.active IS DISTINCT FROM false
    AND ($4::text IS NULL OR strpos(lower(concat_ws(' ', c.record->>'name', c.record#>>'{sheet,epithet}')), lower($4)) > 0)
ORDER BY u.uri COLLATE "C" LIMIT $5 OFFSET (CASE WHEN $3 IS NULL THEN $6 ELSE 0 END)
