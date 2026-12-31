-- The caller names the admission on screen, never a post to fetch from history.
WITH source AS MATERIALIZED (
    SELECT p.*, first.first_rev AS replied_at
    FROM projection.admitted_posts p
    LEFT JOIN projection.record_versions first ON first.uri = p.original_admission_uri AND first.cid = p.original_admission_cid
    WHERE p.world_did = $2 AND p.scene = $3 AND NOT p.withheld
      AND p.admission_uri = $4 AND p.admission_cid = $5
), reply_place AS MATERIALIZED (
    -- Two admissions for A -> B -> A share a place. A second place is
    -- ambiguous even if filtering out a hidden admission would hide the tie.
    SELECT DISTINCT a.epoch, a.place_seq FROM source s
    JOIN projection.admissions a ON a.world_did = $2 AND a.scene = $3
      AND a.post_uri = s.record#>>'{reply,uri}' AND a.post_cid = s.record#>>'{reply,cid}'
    WHERE $6 = 'reply' AND jsonb_typeof(s.record#>'{reply,uri}') = 'string'
      AND jsonb_typeof(s.record#>'{reply,cid}') = 'string'
    LIMIT 2
), target AS (
    SELECT epoch, place_seq, admission_uri, admission_cid FROM source WHERE $6 = 'earlier'
    UNION ALL
    SELECT p.epoch, p.place_seq, p.admission_uri, p.admission_cid FROM reply_place r
    JOIN projection.admitted_posts p USING (epoch, place_seq)
    WHERE p.world_did = $2 AND p.scene = $3 AND NOT p.withheld AND (SELECT count(*) FROM reply_place) = 1
), ordered AS MATERIALIZED (
    -- Rank before fetching any historical bodies. Never bridge a missing
    -- or hidden edit by joining a still older admission with the same CID.
    SELECT a.*, row_number() OVER (ORDER BY a.rev DESC, a.uri COLLATE "C" DESC) AS step,
           t.admission_uri, t.admission_cid
    FROM target t JOIN projection.admissions a USING (epoch, place_seq)
    WHERE a.world_did = $2 AND a.scene = $3
    ORDER BY a.rev DESC, a.uri COLLATE "C" DESC LIMIT 65
), requested AS (
    SELECT a.step FROM ordered a CROSS JOIN source s
    WHERE CASE WHEN $6 = 'earlier' THEN a.step = CASE WHEN $7::text IS NULL THEN 2 ELSE (
        SELECT step + 1 FROM ordered WHERE uri = $7 AND cid = $8 AND step > 1
    ) END ELSE
        a.post_uri = s.record#>>'{reply,uri}' AND a.post_cid = s.record#>>'{reply,cid}'
        AND (a.rev, a.uri COLLATE "C") < (s.replied_at, s.original_admission_uri COLLATE "C")
    END
    ORDER BY a.step LIMIT 1
), candidates AS (
    -- The newer record must point to its immediate predecessor. Old edits
    -- predate previousAdmission; accept omission only on both records.
    SELECT a.step, a.step = r.step AS chosen, a.uri, a.cid, a.post_uri, a.post_cid,
           a.author, a.epoch, a.place_seq,
           CASE WHEN a.step = 1 THEN a.uri = a.admission_uri AND a.cid = a.admission_cid
                ELSE n.post_uri = a.post_uri AND n.author = a.author
                 AND d.record->'replaces' = to_jsonb(a.post_cid)
                 AND (NOT (d.record ? 'previousAdmission' OR p.record ? 'previousAdmission') OR (
                     d.record->'previousAdmission' = jsonb_build_object('uri', a.uri, 'cid', a.cid)
                     AND p.record->'previousAdmission' = d.record->'previousAdmission'
                 )) END AS linked
    FROM ordered a CROSS JOIN requested r
    LEFT JOIN ordered n ON n.step = a.step - 1
    LEFT JOIN projection.records d ON d.uri = n.uri AND d.cid = n.cid
    LEFT JOIN projection.posts p ON p.uri = n.post_uri AND p.cid = n.post_cid
    WHERE a.step <= r.step + CASE WHEN $6 = 'earlier' THEN 1 ELSE 0 END
    UNION ALL
    SELECT 0, false, admission_uri, admission_cid, post_uri, post_cid, author, epoch, place_seq, true
    FROM source WHERE $6 = 'reply'
    UNION ALL
    -- Older hosts allowed edits to add or redirect a reply. Require the
    -- same target on the original, and check its visibility like the edit's.
    SELECT -1, false, s.original_admission_uri, s.original_admission_cid, s.post_uri, s.original_post_cid,
           s.author, s.epoch, s.place_seq, original.record->'reply' = s.record->'reply'
    FROM source s LEFT JOIN projection.posts original ON original.uri = s.post_uri AND original.cid = s.original_post_cid
    WHERE $6 = 'reply' AND (s.original_admission_uri, s.original_admission_cid) <> (s.admission_uri, s.admission_cid)
)
