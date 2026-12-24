-- Keep the cursor anchor even if the viewer just marked that event read.
, activity AS (
    SELECT e.*, r.id IS NOT NULL AS read,
           row_number() OVER (ORDER BY e.rev DESC, e.admission_uri COLLATE "C" DESC) AS position
    FROM events e LEFT JOIN service.inbox_reads r ON r.actor = $1 AND r.id = e.id
), page AS (
    SELECT * FROM activity
    WHERE ($3::text IS NULL OR position > (SELECT position FROM activity WHERE id = $3))
      AND CASE $2::text WHEN 'needs' THEN reply WHEN 'player' THEN player WHEN 'watching' THEN NOT player
                        WHEN 'unread' THEN NOT read ELSE true END
    ORDER BY position LIMIT ($4::bigint + 1)
), counts AS (
    SELECT count(*) AS total, count(*) FILTER (WHERE player) AS player, count(*) FILTER (WHERE reply) AS needs
    FROM activity WHERE NOT read
)
SELECT jsonb_strip_nulls(jsonb_build_object(
    'actor', $1::text,
    'counts', jsonb_build_object('all', total, 'unread', total, 'player', player, 'watching', total - player, 'needs', needs),
    'cursor', CASE WHEN (SELECT count(*) FROM page) > $4 THEN (
        SELECT id FROM page ORDER BY position LIMIT 1 OFFSET ($4 - 1)
    ) END,
    'items', coalesce((SELECT jsonb_agg(jsonb_build_object(
        'id', id, 'kind', CASE WHEN reply THEN 'reply' ELSE 'post' END,
        'role', CASE WHEN player THEN 'player' ELSE 'watching' END,
        'world', world, 'worldName', coalesce(w.display_name, w.handle, world), 'scene', scene, 'title', title, 'author', author,
        'postUri', post_uri, 'postCid', post_cid, 'epoch', epoch, 'seq', place_seq,
        'excerpt', excerpt, 'read', read, 'level', level, 'levelOverride', level_override, 'following', following,
        'createdAt', CASE WHEN octet_length(created_at) <= 64
            AND created_at ~ '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$'
            AND pg_input_is_valid(created_at, 'timestamptz') THEN created_at END
    ) ORDER BY position)
    FROM (SELECT * FROM page ORDER BY position LIMIT $4) displayed
    JOIN worlds w ON w.did = displayed.world AND NOT w.restricted), '[]'::jsonb)
)) FROM counts
