-- Keep a new sealed revision after deletion, not the old text. A stale
-- create must not resurrect it. Allow for JSON escaping 65,536 UTF-8 bytes.
CREATE TABLE service.player_notes (
    key_id bytea PRIMARY KEY CHECK (octet_length(key_id) = 32),
    sealed bytea NOT NULL CHECK (octet_length(sealed) <= 394240)
);
