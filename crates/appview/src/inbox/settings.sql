-- Only show follows whose World and (if specified) scene are still public.
, subscriptions AS (
    SELECT sub.world, sub.scene, jsonb_build_object(
        'world', sub.world, 'worldName', coalesce(sub.display_name, sub.handle, sub.world),
        'scene', nullif(sub.scene, ''), 'title', left(sub.title, 300),
        'following', sub.following, 'level', sub.level,
        'role', CASE WHEN EXISTS (
            SELECT FROM visible_posts p WHERE p.world_did = sub.world AND p.author = $1
        ) THEN 'player' ELSE 'watching' END
    ) AS item
    FROM choices sub WHERE available
)
SELECT jsonb_strip_nulls(jsonb_build_object(
    'actor', $1::text, 'player', coalesce(p.player, 'all'), 'watching', coalesce(p.watching, 'all'),
    'mentions', coalesce(p.mentions, false),
    'email', coalesce(p.email, 'off'), 'push', coalesce(p.push, false),
    'timeZone', coalesce(p.time_zone, 'UTC'), 'quietStart', p.quiet_start, 'quietEnd', p.quiet_end,
    'unavailable', nullif((SELECT count(*) FROM choices WHERE NOT available), 0),
    'subscriptions', coalesce((SELECT jsonb_agg(item ORDER BY world COLLATE "C", scene COLLATE "C") FROM subscriptions), '[]'::jsonb)
)), ARRAY(SELECT DISTINCT world FROM subscriptions), ARRAY[]::text[], stamp, frontier
FROM (VALUES ($1::text)) reader(actor) LEFT JOIN service.inbox_preferences p USING (actor) CROSS JOIN checkpoint
