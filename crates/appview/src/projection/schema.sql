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
    PRIMARY KEY (uri, cid)
);

CREATE INDEX observed_versions_by_revision ON observed_versions (uri, rev DESC, cid);

-- Reusing a deleted post, page or settings key must not restore its old history.
CREATE TABLE version_deletions (
    uri text PRIMARY KEY,
    rev text COLLATE "C" NOT NULL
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
SELECT p.did AS world_did, p.uri, p.cid, p.rev,
       p.record->>'scene' AS scene,
       p.record#>>'{post,uri}' AS post_uri,
       p.record#>>'{post,cid}' AS post_cid,
       p.record->>'author' AS author,
       p.epoch, p.place_seq, p.record ? 'labels' AS labeled
FROM (
    SELECT r.*,
           CASE WHEN jsonb_typeof(r.record#>'{place,epoch}') = 'number' THEN
               CASE WHEN (r.record#>>'{place,epoch}')::numeric BETWEEN 0 AND 9223372036854775807
                         AND trunc((r.record#>>'{place,epoch}')::numeric) = (r.record#>>'{place,epoch}')::numeric
                    THEN (r.record#>>'{place,epoch}')::numeric::bigint END
           END AS epoch,
           CASE WHEN jsonb_typeof(r.record#>'{place,seq}') = 'number' THEN
               CASE WHEN (r.record#>>'{place,seq}')::numeric BETWEEN 0 AND 9223372036854775807
                         AND trunc((r.record#>>'{place,seq}')::numeric) = (r.record#>>'{place,seq}')::numeric
                    THEN (r.record#>>'{place,seq}')::numeric::bigint END
           END AS place_seq
    FROM records r
    WHERE r.collection = 'at.motet.pilot.admission' AND r.cid IS NOT NULL
) p
WHERE p.epoch IS NOT NULL AND p.place_seq IS NOT NULL
    AND jsonb_typeof(p.record->'scene') = 'string'
    AND jsonb_typeof(p.record->'author') = 'string'
    AND jsonb_typeof(p.record#>'{post,uri}') = 'string'
    AND jsonb_typeof(p.record#>'{post,cid}') = 'string';

CREATE VIEW closings AS
SELECT r.did AS world_did, r.record#>>'{admission,uri}' AS admission_uri,
       r.record#>>'{admission,cid}' AS admission_cid,
       r.record#>>'{post,uri}' AS post_uri, r.record#>>'{post,cid}' AS post_cid,
       r.record->>'scene' AS scene, r.record->'place' AS place
FROM records r
WHERE r.collection = 'at.motet.pilot.closing' AND r.cid IS NOT NULL;

-- Select the newest admission before joining the post: an edit whose new
-- version has not arrived must not expose the superseded version again.
-- An admission pins a CID, not an author revision. Only a World closing
-- distinguishes a closed place from a byte-identical recreation.
CREATE VIEW admitted_posts AS
WITH ranked AS (
    SELECT a.*,
           row_number() OVER (
               PARTITION BY a.world_did, a.scene, a.epoch, a.place_seq
               ORDER BY a.rev DESC, a.uri COLLATE "C" DESC
           ) AS rank
    FROM admissions a
)
SELECT a.world_did, a.scene, a.uri AS admission_uri, a.cid AS admission_cid,
       p.uri AS post_uri, p.cid AS post_cid, p.author,
       a.epoch, a.place_seq, p.record,
       -- Keep labeled placements for the author's withdrawal and duplicate-roll
       -- checks. Filtering before ranking could revive a superseded admission.
       a.labeled OR s.record ? 'labels' AS withheld
FROM ranked a
JOIN scenes s ON s.world_did = a.world_did AND s.rkey = a.scene
JOIN posts p ON p.uri = a.post_uri AND p.cid = a.post_cid AND p.author = a.author
    AND jsonb_typeof(p.record->'world') = 'string'
    AND jsonb_typeof(p.record->'scene') = 'string'
    AND p.record->>'world' = a.world_did AND p.record->>'scene' = a.scene
WHERE a.rank = 1
    AND NOT EXISTS (
        SELECT 1 FROM closings c
        WHERE c.world_did = a.world_did
            AND c.admission_uri = a.uri AND c.admission_cid = a.cid
            AND c.post_uri = a.post_uri AND c.post_cid = a.post_cid
            AND c.scene = a.scene
            AND c.place->'epoch' = to_jsonb(a.epoch) AND c.place->'seq' = to_jsonb(a.place_seq)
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
