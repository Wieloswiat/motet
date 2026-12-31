-- A hidden pin must not change the player's notification level or make a
-- reply count. Each caller also checks the World and its public read cutoff.
, visible_scenes AS NOT MATERIALIZED (
    SELECT world_did, rkey, coalesce(nullif(btrim(record->>'title'), ''), 'Untitled') AS title FROM projection.scenes
    WHERE record->>'$type' = 'at.motet.pilot.scene' AND NOT (record ? 'labels')
      AND record->>'state' IN ('planned', 'open', 'closed')
      AND jsonb_typeof(record->'title') = 'string' AND octet_length(record->>'title') <= 1200
), visible_posts AS NOT MATERIALIZED (
    SELECT p.*, s.title, first_pin.first_rev AS rev
    FROM readable_admissions p
    JOIN visible_scenes s ON s.world_did = p.world_did AND s.rkey = p.scene
    JOIN projection.records d ON d.uri = p.admission_uri AND d.cid = p.admission_cid
    -- A redelivery cannot turn a reply to a pending edit into a reply
    -- made after the World admitted that edit.
    JOIN projection.record_versions first_pin ON first_pin.uri = p.original_admission_uri
        AND first_pin.cid = p.original_admission_cid
        AND first_pin.record->>'$type' = 'at.motet.pilot.admission' AND NOT (first_pin.record ? 'labels')
    LEFT JOIN projection.accounts a ON a.did = p.author
    WHERE a.active IS DISTINCT FROM false
      AND d.record->>'$type' = d.collection
      AND p.record->>'$type' = 'at.motet.pilot.post' AND NOT (p.record ? 'labels')
      AND jsonb_typeof(p.record->'body') = 'string' AND octet_length(p.record->>'body') BETWEEN 1 AND 65536
      AND CASE WHEN jsonb_typeof(p.record->'images') = 'array' THEN jsonb_array_length(p.record->'images') BETWEEN 1 AND 4
               ELSE NOT (p.record ? 'images') END
      AND p.record->>'register' IN ('in-character', 'out-of-character')
      AND p.epoch <= 9007199254740991 AND p.place_seq <= 9007199254740991
)
