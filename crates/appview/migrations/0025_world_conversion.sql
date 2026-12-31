-- Record the owner's confirmed operation before dispatch. Losing the start
-- receipt must never let a queued post go to the public PDS again.
ALTER TABLE service.public_post_cutoff
    ADD COLUMN pending_start jsonb CHECK (jsonb_typeof(pending_start) = 'object'),
    ADD COLUMN frozen_cid text,
    ADD COLUMN frozen_records jsonb CHECK (jsonb_typeof(frozen_records) = 'object'),
    ADD COLUMN frozen_revs jsonb CHECK (jsonb_typeof(frozen_revs) = 'object'),
    ADD COLUMN converted boolean NOT NULL DEFAULT false,
    ADD CHECK ((frozen_cid IS NULL AND frozen_records IS NULL AND frozen_revs IS NULL)
        OR (reads_restricted AND frozen_cid IS NOT NULL AND frozen_records IS NOT NULL AND frozen_revs IS NOT NULL)),
    ADD CHECK (NOT converted OR frozen_cid IS NOT NULL);

-- Keep an epoch outside the projection. Every response built across a
-- restriction must be discarded even if its query ran in another process.
CREATE TABLE service.public_read_epoch (
    singleton boolean PRIMARY KEY CHECK (singleton),
    epoch bigint NOT NULL
);
INSERT INTO service.public_read_epoch VALUES (true, 0);
