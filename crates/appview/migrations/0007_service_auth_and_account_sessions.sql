-- Index OAuth grants by account DID so verified service-auth callers can reuse
-- an active unrevoked AppView OAuth grant without storing cookies or unsealing
-- unrelated rows. The sealed grant's own DID is still checked after decryption.
ALTER TABLE service.oauth_sessions
    ADD COLUMN account text,
    ADD COLUMN created_at timestamptz NOT NULL DEFAULT clock_timestamp();
CREATE INDEX oauth_sessions_account
    ON service.oauth_sessions (account, created_at DESC)
    WHERE account IS NOT NULL AND NOT revoked;

-- Single-use replay ledger for inbound service-auth JWTs on AppView write and
-- control methods. Rows expire once the token's signed exp has passed.
CREATE TABLE service.service_auth_jti (
    did text NOT NULL,
    jti text NOT NULL CHECK (octet_length(jti) BETWEEN 1 AND 256),
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (did, jti)
);
CREATE INDEX service_auth_jti_expiry ON service.service_auth_jti (expires_at);
