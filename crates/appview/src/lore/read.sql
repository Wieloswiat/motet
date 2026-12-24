, pages AS (
    SELECT p.*, r.record, ($3::text = '' OR strpos(lower(p.title), lower($3)) > 0
        OR strpos(lower(r.record#>>'{content,body}'), lower($3)) > 0
        OR EXISTS (
            SELECT FROM jsonb_array_elements(r.record#>'{content,info}') fact
            WHERE strpos(lower(fact->>'label'), lower($3)) > 0 OR strpos(lower(fact->>'value'), lower($3)) > 0
        )) AS matches
    FROM lore p JOIN projection.records r USING (uri) ORDER BY title COLLATE "C", p.rkey LIMIT 257
), selected AS (
    SELECT * FROM pages WHERE CASE WHEN $2::text IS NULL THEN matches ELSE rkey = $2 END
    ORDER BY title COLLATE "C", rkey LIMIT 1
), history AS (
    -- Authorize history through a current, visible page in the same snapshot.
    SELECT v.uri, v.cid, v.rev FROM projection.record_versions v JOIN selected s USING (uri)
    ORDER BY v.rev DESC LIMIT 50
)
SELECT p.rkey, p.cid, p.record, p.matches, false AS historical, false AS selected,
       p.title COLLATE "C" AS title, NULL AS rev
FROM public_lore w LEFT JOIN pages p ON p.did = w.did
UNION ALL
SELECT s.rkey, h.cid, v.record, s.matches, true, false, NULL, h.rev
FROM history h JOIN projection.record_versions v USING (uri, cid) JOIN selected s USING (uri)
WHERE octet_length(v.record::text) <= 65536
UNION ALL
-- A bookmark outside the history window still needs this exact URI and CID.
SELECT s.rkey, v.cid, v.record, s.matches, false, true, NULL, NULL
FROM selected s JOIN projection.record_versions v USING (uri)
WHERE v.cid = coalesce($4, s.cid) AND octet_length(v.record::text) <= 65536
ORDER BY historical, title, rkey, rev DESC
