-- A sign-in can start before we know which account the provider will return.
-- Order it against sign-out without relying on clocks across AppView replicas.
CREATE SEQUENCE service.oauth_login_order;
CREATE TABLE service.oauth_sign_outs (
    account text PRIMARY KEY,
    cutoff bigint NOT NULL
);

-- A session from before 0007 has no lookup hint. Check those sealed grants too.
CREATE INDEX oauth_sessions_without_account ON service.oauth_sessions (id)
    WHERE account IS NULL AND NOT revoked;
