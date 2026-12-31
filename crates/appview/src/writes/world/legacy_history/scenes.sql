SELECT s.rkey, s.cid, s.record
FROM visible_scenes v
JOIN projection.scenes s ON s.world_did = v.world_did AND s.rkey = v.rkey
LEFT JOIN safety f ON true
WHERE s.world_did = $2 AND ($3::text IS NULL OR s.rkey = $3)
  AND ($4::text IS NULL OR s.rkey COLLATE "C" > $4)
  AND NOT EXISTS (
      SELECT FROM unnest(f.words) word
      WHERE strpos(lower(normalize(v.title, NFC) COLLATE pg_unicode_fast), word) > 0
  )
ORDER BY s.rkey COLLATE "C" LIMIT $5
