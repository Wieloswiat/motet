-- Keep retry identity, never the draft. An accepted ID remains reserved for its
-- original session's lifetime, even after a result, so expiry cannot resend it.
CREATE TABLE service.members_post_attempts (
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 32),
    id uuid NOT NULL,
    expires_at timestamptz NOT NULL,
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 8192),
    outcome jsonb NOT NULL,
    claim uuid,
    claim_until timestamptz,
    PRIMARY KEY (session_id, id),
    CHECK ((claim IS NULL) = (claim_until IS NULL))
);
CREATE INDEX members_post_attempts_expiry ON service.members_post_attempts (expires_at, session_id, id);
