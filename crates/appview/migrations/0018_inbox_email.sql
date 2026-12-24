-- Enrollment is independent of the PDS mailbox and of any legacy preference.
-- A pending code and the delivery address share one sealed contact. Verification
-- rotates the revision and replaces the contact without its code.
CREATE TABLE service.inbox_email (
    actor text PRIMARY KEY,
    revision uuid NOT NULL UNIQUE,
    sealed bytea NOT NULL,
    verified boolean NOT NULL,
    expires_at timestamptz,
    failures integer NOT NULL DEFAULT 0 CHECK (failures BETWEEN 0 AND 5),
    after_seq bigint CHECK (after_seq >= -1),
    next_check timestamptz,
    CHECK (CASE WHEN verified THEN
        expires_at IS NULL AND failures = 0 AND after_seq IS NOT NULL AND next_check IS NOT NULL
    ELSE
        expires_at IS NOT NULL AND after_seq IS NULL AND next_check IS NULL
    END)
);
CREATE INDEX inbox_email_due ON service.inbox_email (next_check) WHERE verified;
CREATE INDEX inbox_email_expiry ON service.inbox_email (expires_at) WHERE NOT verified;

-- Canceling or replacing a pending address does not reset request limits.
CREATE TABLE service.inbox_email_limits (
    bucket bytea NOT NULL,
    requested_at timestamptz NOT NULL
);
