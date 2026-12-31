-- Look up only the candidate public keys. An earlier appearance does not
-- substitute for a current World listing when assigning or using an NPC.
WITH safety AS (
    SELECT blocked, muted, ARRAY(
        SELECT lower(normalize(word, NFC) COLLATE pg_unicode_fast) FROM unnest(words) word
    ) AS words FROM service.moderation_safety WHERE actor = $1
)
SELECT c.uri, c.cid, c.record AS value
FROM unnest($4::text[]) AS candidate(id)
JOIN projection.records c ON c.uri = 'at://' || $3 || '/at.motet.pilot.character/' || candidate.id
JOIN projection.records l ON l.uri = 'at://' || $2 || '/at.motet.pilot.worldCharacter/' || $3 || '.' || candidate.id
LEFT JOIN safety ON true
WHERE c.did = $3 AND c.collection = 'at.motet.pilot.character' AND c.rkey = candidate.id
  AND c.cid IS NOT NULL AND NOT (c.record ? 'labels')
  AND l.did = $2 AND l.collection = 'at.motet.pilot.worldCharacter' AND l.rkey = $3 || '.' || candidate.id
  AND l.cid IS NOT NULL AND NOT (l.record ? 'labels') AND l.record->>'$type' = l.collection
  AND l.record->'author' = to_jsonb($3::text) AND l.record->'rkey' = to_jsonb(candidate.id)
  AND NOT EXISTS (SELECT FROM projection.accounts WHERE did IN ($1, $2, $3) AND NOT active)
  AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $2 AND started IS NOT NULL)
  AND ($3 = ANY(safety.blocked) OR $3 = ANY(safety.muted) OR $2 = ANY(safety.blocked) OR $2 = ANY(safety.muted)) IS NOT TRUE
  AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = $3 AND $1 = ANY(blocked))
  AND NOT EXISTS (
      SELECT FROM unnest(safety.words) word
      WHERE strpos(lower(normalize(c.record->>'name', NFC) COLLATE pg_unicode_fast), word) > 0
  )
