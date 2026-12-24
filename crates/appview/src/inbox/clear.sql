-- Check consent against the same snapshot used for deletion.
DELETE FROM service.inbox_subscriptions sub USING choices c
WHERE sub.actor = $1 AND sub.world = c.world AND sub.scene = c.scene AND NOT c.available
  AND (SELECT count(*) FROM choices WHERE NOT available) = $2
