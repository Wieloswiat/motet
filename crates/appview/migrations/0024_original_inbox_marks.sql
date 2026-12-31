-- Stop the old AppView before upgrading. v12 keyed a read by the decision
-- on screen. v14 keys it by the first admission, even after an edit.
DO $$
DECLARE
    projection_version integer;
BEGIN
    IF NOT EXISTS (SELECT FROM service.inbox_reads) THEN
        RETURN;
    END IF;
    IF to_regclass('projection.meta') IS NOT NULL AND to_regclass('projection.admitted_posts') IS NOT NULL THEN
        SELECT version INTO projection_version FROM projection.meta;
    END IF;
    IF projection_version IS DISTINCT FROM 12 THEN
        RAISE EXCEPTION 'Restore projection v12 before migrating Inbox read marks';
    END IF;

    -- Keep every observed decision until the chain is checked. A removed
    -- or rewritten admission cannot make two surviving versions adjacent.
    WITH decisions AS (
        SELECT r.did AS world_did, v.record->>'scene' AS scene,
               v.record#>'{place,epoch}' AS epoch, v.record#>'{place,seq}' AS seq,
               v.uri, v.cid, v.rev, r.cid = v.cid AS live, v.record,
               v.record#>>'{post,uri}' AS post_uri, v.record#>>'{post,cid}' AS post_cid
        FROM projection.records r JOIN projection.observed_versions v USING (uri)
        WHERE r.collection = 'at.motet.pilot.admission'
    ), ordered AS (
        SELECT d.*, lag(uri) OVER place AS prior_uri, lag(cid) OVER place AS prior_cid,
               lag(post_cid) OVER place AS prior_post, lag(rev) OVER place AS prior_rev,
               lead(uri) OVER place AS next_uri
        FROM decisions d
        WINDOW place AS (PARTITION BY world_did, scene, epoch, seq ORDER BY rev, uri COLLATE "C")
    ), chains AS (
        SELECT d.world_did, d.scene, d.epoch, d.seq, max(d.post_uri) AS post_uri,
               max(d.uri) FILTER (WHERE prior_uri IS NULL) AS first_uri,
               max(d.cid) FILTER (WHERE prior_uri IS NULL) AS first_cid,
               max(d.uri) FILTER (WHERE next_uri IS NULL) AS last_uri,
               max(d.cid) FILTER (WHERE next_uri IS NULL) AS last_cid,
               -- A changed field can rule out copying a read. It must not
               -- protect a stale mark on the original from deletion.
               count(DISTINCT CASE WHEN jsonb_typeof(p.record) = 'object'
                                   THEN p.record - 'body' - 'roll' - 'previousAdmission' END) = 1
               AND bool_and((d.live AND NOT (d.record ? 'labels')
                   AND d.record->'author' = to_jsonb(p.author)
                   AND p.record->>'$type' = 'at.motet.pilot.post' AND NOT (p.record ? 'labels')
                   AND p.record->'previousAdmission' IS NOT DISTINCT FROM d.record->'previousAdmission'
               ) IS TRUE) AS consistent
        FROM ordered d
        LEFT JOIN projection.posts p ON p.uri = d.post_uri AND p.cid = d.post_cid
        WHERE prior_uri IS NOT NULL OR next_uri IS NOT NULL
        GROUP BY d.world_did, d.scene, d.epoch, d.seq
        HAVING count(DISTINCT d.post_uri) = 1
           AND bool_and((d.record->>'$type' = 'at.motet.pilot.admission'
               AND d.record->'scene' = to_jsonb(d.scene)
               AND d.record#>'{post,uri}' = to_jsonb(d.post_uri) AND d.record#>'{post,cid}' = to_jsonb(d.post_cid)
               AND CASE WHEN prior_uri IS NULL THEN NOT (d.record ?| ARRAY['replaces', 'previousAdmission'])
                   -- A snapshot can carry several decisions at one revision.
                   -- Only distinct URIs can break a tie, as in v12.
                   ELSE (prior_rev, prior_uri COLLATE "C") < (d.rev, d.uri COLLATE "C")
                     AND d.record->'replaces' = to_jsonb(prior_post)
                     AND (NOT (d.record ? 'previousAdmission') OR d.record->'previousAdmission' =
                          jsonb_build_object('uri', prior_uri, 'cid', prior_cid)) END) IS TRUE)
    ), duplicates AS (
        SELECT world_did, scene, post_uri FROM decisions
        GROUP BY world_did, scene, post_uri HAVING count(DISTINCT (epoch, seq)) > 1
    ), closed AS (
        SELECT DISTINCT r.did AS world_did, v.record->>'scene' AS scene,
               v.record#>'{place,epoch}' AS epoch, v.record#>'{place,seq}' AS seq
        FROM projection.records r JOIN projection.observed_versions v USING (uri)
        WHERE r.collection = 'at.motet.pilot.closing'
    ), edits AS MATERIALIZED (
        -- A scene label hides the post, not the reader's choice. Check the
        -- admission and post labels above, independent of scene visibility.
        SELECT c.first_uri, c.first_cid, c.last_uri, c.last_cid,
               c.consistent AND dup.post_uri IS NULL AND del.uri IS NULL AND x.world_did IS NULL AS can_copy
        FROM chains c
        LEFT JOIN duplicates dup USING (world_did, scene, post_uri)
        LEFT JOIN projection.version_deletions del ON del.uri = c.post_uri
        LEFT JOIN closed x USING (world_did, scene, epoch, seq)
        -- IS TRUE lets PostgreSQL hash the v12 selection once instead of
        -- evaluating the admitted_posts view again for each edit.
        WHERE (c.last_uri, c.last_cid) IN (
            SELECT admission_uri, admission_cid FROM projection.admitted_posts
        ) IS TRUE
    ), ids AS (
        -- The old IDs encode the actor, not a searchable World. Hash only
        -- edited places for distinct readers, not every post for every mark.
        SELECT actor, can_copy,
               encode(sha256(convert_to(jsonb_build_array(actor, first_uri, first_cid)::text, 'UTF8')), 'hex') AS original,
               encode(sha256(convert_to(jsonb_build_array(actor, last_uri, last_cid)::text, 'UTF8')), 'hex') AS latest
        FROM (SELECT DISTINCT actor FROM service.inbox_reads) readers CROSS JOIN edits
    ), changed AS MATERIALIZED (
        SELECT i.actor, i.original, first_mark.id AS stale FROM ids i
        LEFT JOIN service.inbox_reads first_mark ON first_mark.actor = i.actor AND first_mark.id = i.original
        LEFT JOIN service.inbox_reads last_mark ON last_mark.actor = i.actor AND last_mark.id = i.latest
        WHERE (first_mark.id IS NOT NULL AND last_mark.id IS NULL)
           OR (first_mark.id IS NULL AND last_mark.id IS NOT NULL AND i.can_copy)
    ), unread AS (
        -- A reader may have marked the edited post unread. An old read of
        -- the original must not override that choice.
        DELETE FROM service.inbox_reads r USING changed c WHERE r.actor = c.actor AND r.id = c.stale
    )
    INSERT INTO service.inbox_reads (actor, id)
    SELECT actor, original FROM changed WHERE stale IS NULL;
END $$;
