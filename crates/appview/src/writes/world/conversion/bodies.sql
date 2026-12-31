-- Each live pin must have its original bytes. A missing join is a mismatch,
-- not permission to skip that record. Closings must target the exact place.
SELECT r.collection, r.cid, r.record, p.record AS post,
       EXISTS (SELECT FROM projection.records d WHERE d.uri = r.record#>>'{post,uri}' AND d.cid IS NULL)
       OR EXISTS (SELECT FROM projection.closings c WHERE c.world_did = $1
           AND c.admission_uri = r.uri AND c.admission_cid = r.cid
           AND c.post_uri = r.record#>>'{post,uri}' AND c.post_cid = r.record#>>'{post,cid}'
           AND c.scene = r.record->>'scene' AND c.place = r.record->'place' AND c.rev > v.first_rev) AS withdrawn
FROM projection.records r
JOIN projection.observed_versions v ON v.uri = r.uri AND v.cid = r.cid AND v.record = r.record
LEFT JOIN projection.observed_versions p ON r.collection = 'at.motet.pilot.admission'
    AND p.uri = r.record#>>'{post,uri}' AND p.cid = r.record#>>'{post,cid}'
WHERE r.did = $1 AND r.cid IS NOT NULL
    AND r.collection IN ('at.motet.pilot.scene', 'at.motet.pilot.admission', 'at.motet.pilot.closing')
    AND (r.collection = 'at.motet.pilot.scene' OR EXISTS (
        SELECT FROM projection.scenes s WHERE s.world_did = $1 AND s.rkey = r.record->>'scene'
    ))
    AND (r.collection <> 'at.motet.pilot.admission' OR NOT (r.record ? 'previousAdmission') OR EXISTS (
        SELECT FROM projection.records a WHERE a.did = $1 AND a.collection = 'at.motet.pilot.admission'
          AND a.uri = r.record#>>'{previousAdmission,uri}' AND a.cid = r.record#>>'{previousAdmission,cid}'
          AND a.record->'scene' = r.record->'scene' AND a.record->'place' = r.record->'place'
          AND a.record#>>'{post,uri}' = r.record#>>'{post,uri}' AND a.record#>>'{post,cid}' = r.record->>'replaces'
          AND a.rev < r.rev
    ))
    AND (r.collection <> 'at.motet.pilot.closing' OR EXISTS (
        SELECT FROM projection.records a WHERE a.did = $1 AND a.collection = 'at.motet.pilot.admission'
          AND a.uri = r.record#>>'{admission,uri}' AND a.cid = r.record#>>'{admission,cid}'
          AND a.record->'scene' = r.record->'scene' AND a.record->'post' = r.record->'post'
          AND a.record->'place' = r.record->'place' AND a.rev < r.rev
    ))
