-- Public tables and views from AppView 6da2eb890, projection version 12.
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
