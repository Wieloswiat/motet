-- One short-lived browser choice, never a post attempt or reader grant.
CREATE TABLE service.members_scene_continuations (
    session_id bytea PRIMARY KEY REFERENCES service.oauth_sessions (id) ON DELETE CASCADE,
    id uuid NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    purpose text NOT NULL CHECK (purpose IN ('read', 'post')),
    status text NOT NULL CHECK (status IN ('opening', 'selected', 'authorizing', 'ready', 'denied', 'retry')),
    -- Nonce of one PAR attempt, distinct from the user-visible comparison ID.
    authorization_nonce uuid,
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 4096),
    CHECK ((status = 'authorizing') = (authorization_nonce IS NOT NULL))
);
CREATE INDEX members_scene_continuation_expiry ON service.members_scene_continuations (expires_at);
