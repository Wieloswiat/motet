SELECT m.archive_seq, m.tableoid::bigint AS projection_id, f.revision, g.frozen_cid, session.generation
FROM service.public_post_cutoff g CROSS JOIN projection.meta m
JOIN service.oauth_sessions session ON session.id = $4 AND NOT session.refreshing
    AND NOT session.revoked AND session.expires_at > clock_timestamp()
LEFT JOIN service.moderation_safety f ON f.actor = $1
WHERE g.world = $2 AND g.converted AND g.reads_restricted AND g.frozen_cid IS NOT NULL
  AND NOT EXISTS (SELECT FROM projection.accounts WHERE did IN ($1, $2) AND NOT active)
  AND ($2 = ANY(f.blocked) OR $2 = ANY(f.muted)) IS NOT TRUE
  AND NOT EXISTS (
      SELECT FROM service.moderation_safety
      WHERE (actor = $2 OR actor = ANY($3)) AND $1 = ANY(blocked)
  )
