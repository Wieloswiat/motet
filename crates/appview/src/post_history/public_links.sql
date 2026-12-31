
-- v.record is returned with its CID. Omit the record instead of stripping a
-- field and pretending the altered bytes still match. Use exact indexed
-- lookups: an edit or deletion cannot change the linked version's World.
AND NOT EXISTS (
    SELECT FROM (VALUES (v.record->'reply'), (v.record->'post'), (v.record->'request'),
                        (v.record->'opportunity'), (v.record->'admission'), (v.record->'previousAdmission')) link(pin)
    WHERE pin IS NOT NULL AND (
        (SELECT reads_restricted FROM service.public_post_cutoff WHERE world = split_part(pin->>'uri', '/', 3))
        OR (SELECT reads_restricted FROM service.public_post_cutoff WHERE world = (
            SELECT target.record->>'world' FROM projection.observed_versions target
            WHERE target.uri = pin->>'uri' AND target.cid = pin->>'cid'
        ))
    )
)
