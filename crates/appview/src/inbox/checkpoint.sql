-- Include the same snapshot as the result, then compare again before release.
-- At most 100 subscriptions. A safety change replaces the entire revision.
, checkpoint AS (
    SELECT coalesce(m.archive_seq, -1) AS frontier, sha256(convert_to(jsonb_build_array(m.tableoid, m.version, p,
        (SELECT epoch FROM service.public_read_epoch),
        (SELECT revision FROM service.moderation_safety WHERE actor = $1),
        (SELECT jsonb_agg(sub ORDER BY world COLLATE "C", scene COLLATE "C")
         FROM service.inbox_subscriptions sub WHERE actor = $1)
    )::text, 'UTF8')) AS stamp
    FROM projection.meta m LEFT JOIN service.inbox_preferences p ON p.actor = $1
)
