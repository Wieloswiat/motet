-- Projections: everything here is rebuilt from the archive, never migrated.
-- A change to this file bumps PROJECTION_VERSION in projection/mod.rs, and
-- the AppView rebuilds into a fresh schema and swaps it in.
--
-- Runs with search_path set to the schema being built, so names are
-- unqualified.

CREATE TABLE meta (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    version integer NOT NULL,
    -- The last archive segment applied.
    archive_seq bigint
);

-- The current state of every record seen. A deletion leaves a row with no
-- CID, so an older create delivered late can't bring the record back.
CREATE TABLE records (
    uri text PRIMARY KEY,
    did text NOT NULL,
    collection text NOT NULL,
    rkey text NOT NULL,
    -- Revisions are TIDs: byte order is commit order.
    rev text COLLATE "C" NOT NULL,
    cid text,
    record jsonb
);
CREATE INDEX records_by_collection ON records (collection, did);

-- Keep the latest revision that carried each pin. Recreating the same
-- bytes after a deletion gives that pin a newer revision, not a new CID.
CREATE TABLE observed_versions (
    uri text NOT NULL,
    cid text NOT NULL,
    rev text COLLATE "C" NOT NULL,
    record jsonb NOT NULL,
    -- A redelivery or byte-identical recreation must not count as a new pin.
    first_seq bigint NOT NULL,
    -- Repo order and archive arrival order are independent. Reissuing the same
    -- admission must not move an old decision past a correction or a reply.
    first_rev text COLLATE "C" NOT NULL,
    PRIMARY KEY (uri, cid)
);

CREATE INDEX observed_versions_by_revision ON observed_versions (uri, rev DESC, cid);

-- Reusing a deleted post, page or settings key must not restore its old history.
CREATE TABLE version_deletions (
    uri text NOT NULL,
    rev text COLLATE "C" NOT NULL,
    PRIMARY KEY (uri, rev)
);

-- Replies and scene admissions must agree on which versions are available.
CREATE VIEW record_versions AS
SELECT v.* FROM observed_versions v
WHERE NOT EXISTS (
    SELECT 1 FROM version_deletions d WHERE d.uri = v.uri AND d.rev >= v.rev
);

-- A Space repository has its own revision history, separate from the
-- author's public repository. Keep tombstones to reject stale deliveries.
CREATE TABLE space_records (
    space text NOT NULL,
    did text NOT NULL,
    collection text NOT NULL,
    rkey text NOT NULL,
    rev text COLLATE "C" NOT NULL,
    cid text,
    record jsonb,
    PRIMARY KEY (space, did, collection, rkey)
);

CREATE TABLE accounts (
    did text PRIMARY KEY,
    handle text,
    active boolean NOT NULL DEFAULT true,
    status text
);

-- A legacy declaration or a public Motet scene identifies a World. A beta
-- declaration alone could belong to any group (for example a photo club).
CREATE VIEW world_dids AS
SELECT DISTINCT did FROM records LEFT JOIN accounts USING (did)
WHERE active IS DISTINCT FROM false AND cid IS NOT NULL AND (
    (collection = 'group.opensocial.declaration' AND rkey = 'self'
        AND jsonb_typeof(record->'meta') = 'string')
    OR (collection = 'at.motet.pilot.scene' AND jsonb_typeof(record) = 'object')
);

-- A declaration is a discovery hint, not permission to read. Prefer the
-- beta declaration if both exist, even if its meta Space refuses access.
CREATE VIEW public_world_meta AS
SELECT DISTINCT ON (did) did, space, profile FROM (
    SELECT did, 'at:space/' || did || '/org.atgrp.meta/self' AS space,
           'org.atgrp.about' AS profile, 1 AS priority
    FROM records
    WHERE collection = 'org.atgrp.declaration' AND rkey = 'self' AND cid IS NOT NULL
        AND record->>'$type' = collection
    UNION ALL
    SELECT did, 'at:space/' || did || '/group.opensocial.meta/self', 'group.opensocial.profile', 0
    FROM records
    WHERE collection = 'group.opensocial.declaration' AND rkey = 'self' AND cid IS NOT NULL
        AND record->>'meta' IN (
            'at:space/' || did || '/group.opensocial.meta/self',
            'at://' || did || '/space/group.opensocial.meta/self'
        )
) candidates JOIN world_dids USING (did)
ORDER BY did, priority DESC;

CREATE VIEW worlds AS
SELECT w.did, a.handle,
       CASE WHEN jsonb_typeof(p.record->'displayName') = 'string'
            THEN p.record->>'displayName' END AS display_name
FROM world_dids w
LEFT JOIN accounts a ON a.did = w.did
LEFT JOIN public_world_meta m ON m.did = w.did
LEFT JOIN space_records p ON p.space = m.space AND p.did = w.did
    AND p.collection = m.profile AND p.rkey = 'self' AND p.cid IS NOT NULL;

CREATE VIEW scenes AS
SELECT did AS world_did, rkey, uri, cid, record,
       CASE WHEN jsonb_typeof(record->'cast') = 'array' THEN record->'cast' END AS cast_dids,
       CASE WHEN jsonb_typeof(record->'openedBy') = 'string' THEN record->>'openedBy' END AS opened_by
FROM records
WHERE collection = 'at.motet.pilot.scene' AND cid IS NOT NULL
    AND jsonb_typeof(record) = 'object';

-- An unadmitted edit must not displace the admitted version. Require a
-- live record, not a match against its current CID.
CREATE VIEW posts AS
SELECT r.did AS author, v.uri, v.cid, v.record
FROM records r
JOIN record_versions v ON v.uri = r.uri
WHERE r.collection = 'at.motet.pilot.post' AND r.cid IS NOT NULL;

-- Lexicon validation is a separate ingestion stage. A bad place must not
-- make every read of a scene fail or turn an invalid value into a position.
CREATE VIEW admissions AS
SELECT p.did AS world_did, p.uri, p.cid, p.first_rev AS rev,
       p.record->>'scene' AS scene,
       p.record#>>'{post,uri}' AS post_uri,
       p.record#>>'{post,cid}' AS post_cid,
       p.record->>'author' AS author,
       p.epoch, p.place_seq, p.record ? 'labels' AS labeled,
       p.record->'replaces' AS replaced, p.record->'previousAdmission' AS predecessor,
       p.live
FROM (
    SELECT r.did, v.*, r.cid IS NOT DISTINCT FROM v.cid AS live,
           CASE WHEN jsonb_typeof(v.record#>'{place,epoch}') = 'number' THEN
               CASE WHEN (v.record#>>'{place,epoch}')::numeric BETWEEN 0 AND 9223372036854775807
                         AND trunc((v.record#>>'{place,epoch}')::numeric) = (v.record#>>'{place,epoch}')::numeric
                    THEN (v.record#>>'{place,epoch}')::numeric::bigint END
           END AS epoch,
           CASE WHEN jsonb_typeof(v.record#>'{place,seq}') = 'number' THEN
               CASE WHEN (v.record#>>'{place,seq}')::numeric BETWEEN 0 AND 9223372036854775807
                         AND trunc((v.record#>>'{place,seq}')::numeric) = (v.record#>>'{place,seq}')::numeric
                    THEN (v.record#>>'{place,seq}')::numeric::bigint END
           END AS place_seq
    FROM records r JOIN observed_versions v ON v.uri = r.uri
    WHERE r.collection = 'at.motet.pilot.admission'
) p
WHERE p.epoch IS NOT NULL AND p.place_seq IS NOT NULL
    AND jsonb_typeof(p.record->'scene') = 'string'
    AND jsonb_typeof(p.record->'author') = 'string'
    AND jsonb_typeof(p.record#>'{post,uri}') = 'string'
    AND jsonb_typeof(p.record#>'{post,cid}') = 'string';

-- Closings remain effective if a publisher later removes or reissues them.
CREATE VIEW closings AS
SELECT r.did AS world_did, v.record#>>'{admission,uri}' AS admission_uri,
       v.record#>>'{admission,cid}' AS admission_cid,
       v.record#>>'{post,uri}' AS post_uri, v.record#>>'{post,cid}' AS post_cid,
       v.record->>'scene' AS scene, v.record->'place' AS place, v.first_rev AS rev
FROM records r JOIN observed_versions v ON v.uri = r.uri
WHERE r.collection = 'at.motet.pilot.closing';

-- Keep the newest decision even if the body is missing or the World removed
-- the decision. Filtering before ranking could reveal the preceding version.
-- The first decision identifies one Inbox event and the only possible roll.
CREATE VIEW admitted_posts AS
WITH ranked AS (
    SELECT a.*, row_number() OVER place AS rank,
           last_value(uri) OVER place AS original_admission_uri,
           last_value(cid) OVER place AS original_admission_cid,
           last_value(post_cid) OVER place AS original_post_cid,
           last_value(rev) OVER place AS original_rev,
           bool_and(live AND NOT labeled) OVER place AS intact,
           lead(uri) OVER place AS prior_uri, lead(cid) OVER place AS prior_cid,
           lead(post_cid) OVER place AS prior_post_cid,
           lead(post_uri) OVER place AS prior_post_uri, lead(author) OVER place AS prior_author
    FROM admissions a
    WINDOW place AS (PARTITION BY world_did, scene, epoch, place_seq
        ORDER BY rev DESC, uri COLLATE "C" DESC, cid COLLATE "C" DESC
        ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)
), checked AS (
    SELECT a.*, bool_and((CASE WHEN prior_uri IS NULL THEN replaced IS NULL AND predecessor IS NULL
        ELSE post_uri = prior_post_uri AND author = prior_author AND replaced = to_jsonb(prior_post_cid)
            AND (predecessor IS NULL OR predecessor = jsonb_build_object('uri', prior_uri, 'cid', prior_cid))
        END) IS TRUE) OVER (PARTITION BY world_did, scene, epoch, place_seq) AS linked
    FROM ranked a
)
SELECT a.world_did, a.scene, a.uri AS admission_uri, a.cid AS admission_cid,
       a.original_admission_uri, a.original_admission_cid, a.original_post_cid, a.intact,
       p.uri AS post_uri, p.cid AS post_cid, p.author,
       a.epoch, a.place_seq, p.record,
       -- Keep withheld placements for author withdrawal and duplicate-roll checks.
       NOT a.live OR a.labeled OR s.record ? 'labels' OR NOT a.linked
       OR a.predecessor IS DISTINCT FROM p.record->'previousAdmission'
       OR (deletions.n IS NOT NULL AND deletions.n > (
           -- Author and World revisions are separate clocks. Every observed
           -- withdrawal needs a distinct closed place before this new one.
           SELECT count(DISTINCT (old.epoch, old.place_seq))
           FROM closings c JOIN admissions old ON old.uri = c.admission_uri AND old.cid = c.admission_cid
               AND old.post_uri = c.post_uri AND old.post_cid = c.post_cid
               AND old.world_did = c.world_did AND old.scene = c.scene AND old.rev < c.rev
               AND c.place->'epoch' = to_jsonb(old.epoch) AND c.place->'seq' = to_jsonb(old.place_seq)
           WHERE c.world_did = a.world_did AND c.scene = a.scene AND c.post_uri = a.post_uri
               AND c.rev < a.original_rev AND (old.epoch, old.place_seq) <> (a.epoch, a.place_seq)
       )) AS withheld
FROM checked a
JOIN scenes s ON s.world_did = a.world_did AND s.rkey = a.scene
JOIN posts p ON p.uri = a.post_uri AND p.cid = a.post_cid AND p.author = a.author
    AND jsonb_typeof(p.record->'world') = 'string'
    AND jsonb_typeof(p.record->'scene') = 'string'
    AND p.record->>'world' = a.world_did AND p.record->>'scene' = a.scene
LEFT JOIN (SELECT uri, count(*) AS n FROM version_deletions GROUP BY uri) deletions ON deletions.uri = a.post_uri
WHERE a.rank = 1
    AND NOT EXISTS (
        SELECT 1 FROM closings c
        WHERE c.world_did = a.world_did
            AND c.admission_uri = a.uri AND c.admission_cid = a.cid
            AND c.post_uri = a.post_uri AND c.post_cid = a.post_cid
            AND c.scene = a.scene
            AND c.place->'epoch' = to_jsonb(a.epoch) AND c.place->'seq' = to_jsonb(a.place_seq)
    );

-- Only the original pair can attest a roll or an NPC. Count placements
-- before pagination or withholding: hiding a second one cannot make a pin unique.
CREATE VIEW scene_posts AS
WITH placed AS (
    SELECT p.*, count(*) OVER (PARTITION BY world_did, scene, post_uri) AS placements
    FROM admitted_posts p
)
SELECT p.*,
       CASE WHEN octet_length((d.record->'roll')::text) <= 512 AND octet_length((v.record->'roll')::text) <= 512
            THEN d.record->'roll' END AS roll,
       CASE WHEN d.record ? 'roll' AND octet_length((v.record->'roll')::text) <= 512
            THEN jsonb_build_object('roll', v.record->'roll', 'body', v.record->'body') END AS requested_by,
       CASE WHEN jsonb_typeof(d.record->'npcGrant') = 'string' AND d.record->'npcGrant' = v.record#>'{npc,grant}'
            THEN d.record->>'npcGrant' END AS npc_grant,
       CASE WHEN d.record ? 'roll' AND jsonb_typeof(d.record->'rollPrompt') = 'string'
                 AND d.record->'rollPrompt' = v.record->'rollPrompt'
            THEN d.record->>'rollPrompt' END AS roll_prompt
FROM placed p
LEFT JOIN records d ON d.uri = p.original_admission_uri AND d.cid = p.original_admission_cid
LEFT JOIN record_versions v ON v.uri = p.post_uri AND v.cid = p.original_post_cid
    AND d.record ?| ARRAY['roll', 'npcGrant'] AND d.record->>'$type' = d.collection
    AND p.placements = 1 AND p.intact AND NOT p.withheld
    AND p.record->>'$type' = 'at.motet.pilot.post'
    AND v.record->>'$type' = 'at.motet.pilot.post' AND NOT (v.record ? 'labels')
    AND v.record->'world' = to_jsonb(p.world_did) AND v.record->'scene' = to_jsonb(p.scene)
    AND jsonb_typeof(v.record->'body') = 'string' AND octet_length(v.record->>'body') BETWEEN 1 AND 65536
    AND (p.record - 'body' - 'roll' - 'previousAdmission') = (v.record - 'body' - 'roll' - 'previousAdmission')
    AND NOT EXISTS (
        SELECT FROM closings x WHERE x.world_did = p.world_did AND x.scene = p.scene
          AND x.admission_uri = d.uri AND x.admission_cid = d.cid
          AND x.post_uri = v.uri AND x.post_cid = v.cid
          AND x.place->'epoch' = to_jsonb(p.epoch) AND x.place->'seq' = to_jsonb(p.place_seq)
    );

-- Members-only projections store scoped pins, not record bodies or titles.
CREATE TABLE private_heads (
    space text NOT NULL,
    generation text NOT NULL,
    repo text NOT NULL,
    rev text COLLATE "C" NOT NULL,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    archive_seq bigint NOT NULL,
    evidence_format smallint NOT NULL CHECK (evidence_format IN (2, 3)),
    evidence bytea NOT NULL CHECK (octet_length(evidence) = 16),
    PRIMARY KEY (space, generation, repo)
);
CREATE TABLE private_versions (
    space text NOT NULL,
    generation text NOT NULL,
    repo text NOT NULL,
    collection text NOT NULL,
    rkey text NOT NULL,
    cid text NOT NULL,
    payload bytea CHECK (octet_length(payload) = 16),
    retained_seq bigint,
    retention text NOT NULL,
    decision jsonb,
    CHECK (
        (retention = 'legacy' AND payload IS NOT NULL AND retained_seq IS NULL)
        OR (retention = 'never' AND payload IS NULL AND retained_seq IS NULL AND decision IS NULL)
        OR (retention = 'retained' AND payload IS NOT NULL AND retained_seq IS NOT NULL AND decision IS NULL)
    ),
    PRIMARY KEY (space, generation, repo, collection, rkey, cid)
);
-- A returned address must not inherit an older admission. This records
-- observed removals in the author's own repo, not inferred payload loss.
CREATE TABLE private_removals (
    space text NOT NULL,
    generation text NOT NULL,
    repo text NOT NULL,
    collection text NOT NULL,
    rkey text NOT NULL,
    last_removed_rev text COLLATE "C" NOT NULL,
    last_removed_seq bigint NOT NULL,
    PRIMARY KEY (space, generation, repo, collection, rkey)
);
CREATE TABLE private_current (
    space text NOT NULL,
    generation text NOT NULL,
    repo text NOT NULL,
    collection text NOT NULL,
    rkey text NOT NULL,
    cid text NOT NULL,
    PRIMARY KEY (space, generation, repo, collection, rkey),
    FOREIGN KEY (space, generation, repo, collection, rkey, cid)
        REFERENCES private_versions (space, generation, repo, collection, rkey, cid)
);
