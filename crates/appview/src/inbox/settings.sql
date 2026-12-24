-- Only show follows whose World and (if specified) scene are still public.
, subscriptions AS (
    SELECT sub.world, sub.scene, jsonb_build_object(
        'world', sub.world, 'worldName', coalesce(w.display_name, w.handle, w.did),
        'scene', nullif(sub.scene, ''), 'title', left(s.title, 300),
        'following', sub.following, 'level', sub.level,
        'role', CASE WHEN EXISTS (
            SELECT FROM visible_posts p WHERE p.world_did = w.did AND p.author = $1
        ) THEN 'player' ELSE 'watching' END
    ) AS item
    FROM service.inbox_subscriptions sub JOIN worlds w ON w.did = sub.world
    LEFT JOIN visible_scenes s ON s.world_did = w.did AND s.rkey = sub.scene
    WHERE sub.actor = $1 AND NOT w.restricted AND (sub.scene = '' OR s.rkey IS NOT NULL)
)
SELECT jsonb_strip_nulls(jsonb_build_object(
    'actor', $1::text, 'player', coalesce(p.player, 'all'), 'watching', coalesce(p.watching, 'all'),
    'email', coalesce(p.email, 'off'), 'push', coalesce(p.push, false),
    'timeZone', coalesce(p.time_zone, 'UTC'), 'quietStart', p.quiet_start, 'quietEnd', p.quiet_end,
    'subscriptions', coalesce((SELECT jsonb_agg(item ORDER BY world COLLATE "C", scene COLLATE "C") FROM subscriptions), '[]'::jsonb)
)) FROM (VALUES ($1::text)) reader(actor) LEFT JOIN service.inbox_preferences p USING (actor)
