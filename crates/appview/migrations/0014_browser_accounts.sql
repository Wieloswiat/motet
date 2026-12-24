-- A multi-account browser must present the entire current cookie, in order.
-- Keep the original session id for outbox jobs and private consent ownership.
ALTER TABLE service.oauth_sessions
    ADD COLUMN browser_binding bytea CHECK (octet_length(browser_binding) = 32);

-- Only ordinary sign-ins share a browser slot. NULL leaves private consent,
-- scene callbacks and receipt proofs independent of sign-in attempts.
ALTER TABLE service.oauth_pending_logins ADD COLUMN exchanging boolean;
CREATE UNIQUE INDEX oauth_current_login ON service.oauth_pending_logins (browser_binding)
    WHERE exchanging IS NOT NULL;
