-- Listing and clearing must agree even if only the scene has disappeared.
, choices AS (
    SELECT sub.world, sub.scene, sub.following, sub.level, w.display_name, w.handle, s.title,
           w.did IS NOT NULL AND (sub.scene = '' OR s.rkey IS NOT NULL) AS available
    FROM service.inbox_subscriptions sub
    LEFT JOIN worlds w ON w.did = sub.world AND NOT w.restricted
        AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = sub.world AND $1 = ANY(blocked))
    LEFT JOIN visible_scenes s ON s.world_did = w.did AND s.rkey = sub.scene
    WHERE sub.actor = $1
)
