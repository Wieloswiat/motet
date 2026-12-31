-- A mention only highlights a post the reader already receives. Check the
-- first body as well as today's. A later edit cannot add recipients.
, attention AS (
    SELECT e.*, coalesce(p.mentions, false) AND NOT e.reply AND EXISTS (
        SELECT FROM projection.scenes s
        JOIN safe_versions original ON original.uri = e.post_uri AND original.cid = e.original_post_cid
        JOIN projection.record_versions current_post ON current_post.uri = e.post_uri AND current_post.cid = e.post_cid
        CROSS JOIN LATERAL (
            SELECT CASE WHEN jsonb_typeof(original.record->'mentions') = 'array'
                        THEN original.record->'mentions' END AS recipients
        ) m
        WHERE s.world_did = e.world AND s.rkey = e.scene AND s.cast_dids ? e.author
          AND original.record->'world' = to_jsonb(e.world) AND original.record->'scene' = to_jsonb(e.scene)
          AND current_post.record->'mentions' = m.recipients
          AND m.recipients ? $1 AND NOT (m.recipients ? e.author)
          AND CASE WHEN jsonb_array_length(m.recipients) BETWEEN 1 AND 8 THEN (
              SELECT count(*) = count(DISTINCT did) AND bool_and(s.cast_dids ? did)
              FROM jsonb_array_elements_text(m.recipients) member(did)
          ) END
    ) AS mention
    FROM events e LEFT JOIN service.inbox_preferences p ON p.actor = $1
-- Keep the cursor anchor even if the viewer just marked that event read.
), activity AS (
    SELECT e.*, r.id IS NOT NULL AS read,
           row_number() OVER (ORDER BY e.rev DESC, e.admission_uri COLLATE "C" DESC) AS position
    FROM attention e LEFT JOIN service.inbox_reads r ON r.actor = $1 AND r.id = e.id
), page AS (
    SELECT * FROM activity
    WHERE ($3::text IS NULL OR position > (SELECT position FROM activity WHERE id = $3))
      AND CASE $2::text WHEN 'needs' THEN reply OR mention WHEN 'needsUnread' THEN (reply OR mention) AND NOT read
                        WHEN 'player' THEN player WHEN 'watching' THEN NOT player
                        WHEN 'unread' THEN NOT read ELSE true END
    ORDER BY position LIMIT ($4::bigint + 1)
), counts AS (
    SELECT count(*) AS total, count(*) FILTER (WHERE player) AS player, count(*) FILTER (WHERE reply OR mention) AS needs
    FROM activity WHERE NOT read
)
SELECT jsonb_strip_nulls(jsonb_build_object(
    'actor', $1::text,
    'counts', jsonb_build_object('all', total, 'unread', total, 'player', player, 'watching', total - player, 'needs', needs),
    'cursor', CASE WHEN (SELECT count(*) FROM page) > $4 THEN (
        SELECT id FROM page ORDER BY position LIMIT 1 OFFSET ($4 - 1)
    ) END,
    'items', coalesce((SELECT jsonb_agg(jsonb_build_object(
        'id', id, 'kind', CASE WHEN reply THEN 'reply' WHEN mention THEN 'mention' ELSE 'post' END,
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
)), ARRAY(SELECT DISTINCT world FROM events), ARRAY(SELECT DISTINCT author FROM events),
   stamp, frontier FROM counts CROSS JOIN checkpoint
