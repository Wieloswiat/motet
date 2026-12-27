-- One explicit mark, not a reading log. The keyed lookup binds the reader,
-- Space and generation. The only sealed value is the furthest place.
CREATE TABLE service.members_scene_progress (
    key_id bytea PRIMARY KEY CHECK (octet_length(key_id) = 32),
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 128)
);
