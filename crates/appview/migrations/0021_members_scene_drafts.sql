-- One explicit draft per account, Space and generation. Seal the revision
-- with the prose. JSON escapes can expand each of 65,536 bytes sixfold.
CREATE TABLE service.members_scene_drafts (
    key_id bytea PRIMARY KEY CHECK (octet_length(key_id) = 32),
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 394240)
);
