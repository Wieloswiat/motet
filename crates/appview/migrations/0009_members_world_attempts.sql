-- A browser-owned World creation survives provider redirects without making an
-- OAuth callback a publication command. Keep signed genesis only in ciphertext.
CREATE TABLE service.members_world_attempts (
    id uuid PRIMARY KEY,
    owner text NOT NULL,
    session_id bytea NOT NULL CHECK (octet_length(session_id) = 32),
    phase text NOT NULL CHECK (phase IN ('preparing', 'reserving', 'reserved', 'staged', 'finishing', 'created', 'abandoned')),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    expires_at timestamptz NOT NULL,
    sealed bytea,
    created_lookup bytea CHECK (octet_length(created_lookup) = 32),
    CHECK ((phase = 'abandoned') = (sealed IS NULL)),
    CHECK ((phase = 'created') = (created_lookup IS NOT NULL))
);

CREATE INDEX members_world_draft_expiry ON service.members_world_attempts (expires_at, id)
    WHERE phase IN ('preparing', 'reserving', 'reserved', 'staged');
CREATE INDEX members_world_abandoned_expiry ON service.members_world_attempts (expires_at, id)
    WHERE phase = 'abandoned';
CREATE UNIQUE INDEX members_world_created_owner ON service.members_world_attempts (owner, created_lookup)
    WHERE phase = 'created';
