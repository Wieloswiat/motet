-- Rank and claim use separate statements so the claim sees changes committed
-- during ranking. Compare local clock readings to cover both occurrences of a
-- repeated hour. An unknown time zone cannot authorize a check.
, schedule AS MATERIALIZED (
    SELECT m.tableoid AS projection_id, m.archive_seq, a.active IS DISTINCT FROM false AS active,
           p.quiet_start COLLATE "C" AS quiet_start, p.quiet_end COLLATE "C" AS quiet_end,
           to_char(coalesce($4::timestamptz, clock_timestamp()) AT TIME ZONE z.name,
                   'HH24:MI') COLLATE "C" AS local_time,
           p.player, p.watching
    FROM projection.meta m
    LEFT JOIN projection.accounts a ON a.did = $1
    LEFT JOIN service.inbox_preferences p ON p.actor = $1
    JOIN pg_timezone_names z ON z.name = coalesce(p.time_zone, 'UTC')
    -- -1 means the archive was empty at verification. Segment zero is real.
    WHERE m.version = $3 AND m.archive_seq >= 0 AND m.archive_seq >= $2 AND $2 >= -1
), ready AS (
    -- The reader has at most 100 subscriptions. Compare them and the safety
    -- revision instead of ranking the entire feed again to detect a mute.
    SELECT archive_seq, active, sha256(convert_to(jsonb_build_array(projection_id, player, watching,
        (SELECT epoch FROM service.public_read_epoch),
        (SELECT revision FROM service.moderation_safety WHERE actor = $1),
        (SELECT jsonb_agg(jsonb_build_array(world, scene, following, level)
                          ORDER BY world COLLATE "C", scene COLLATE "C")
         FROM service.inbox_subscriptions WHERE actor = $1)
    )::text, 'UTF8')) AS settings
    FROM schedule
    WHERE (quiet_start IS NULL AND quiet_end IS NULL) OR (
        quiet_start ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'
        AND quiet_end ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'
        AND CASE WHEN quiet_start < quiet_end THEN local_time < quiet_start OR local_time >= quiet_end
                 WHEN quiet_start > quiet_end THEN local_time >= quiet_end AND local_time < quiet_start END
    )
)
