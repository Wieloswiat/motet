-- The tenor owns the operation receipt. Keep only the immutable request needed
-- to replay a private open under its original browser session.
CREATE TABLE service.members_scene_open_attempts (
    id uuid PRIMARY KEY,
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 32),
    expires_at timestamptz NOT NULL,
    session_expires_at timestamptz NOT NULL,
    attempted boolean NOT NULL DEFAULT false,
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 8192),
    CHECK (expires_at <= session_expires_at)
);
CREATE INDEX members_scene_open_expiry ON service.members_scene_open_attempts (expires_at, id);
CREATE INDEX members_scene_open_session ON service.members_scene_open_attempts (session_id, expires_at);
