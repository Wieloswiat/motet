-- Reports belong to Motet, not a World or its archive. Keep the exact public
-- reference, never a copy of the reported prose. A receipt survives deletion.
CREATE TABLE service.platform_reports (
    id uuid PRIMARY KEY,
    reporter text NOT NULL,
    op uuid NOT NULL,
    subject text NOT NULL CHECK (subject <> reporter),
    uri text,
    cid text,
    reason text NOT NULL CHECK (reason IN ('rules', 'harassment', 'sexual', 'spam', 'impersonation', 'danger', 'other')),
    note text CHECK (octet_length(note) <= 8000),
    created_at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved', 'dismissed')),
    closed_at timestamptz,
    reviewed_by text CHECK (reviewed_by <> reporter AND reviewed_by <> subject),
    UNIQUE (reporter, op),
    CHECK ((uri IS NULL) = (cid IS NULL)),
    CHECK (reason <> 'rules' OR uri IS NOT NULL),
    CHECK ((status = 'open') = (closed_at IS NULL)),
    CHECK ((status = 'open') = (reviewed_by IS NULL))
);
CREATE INDEX platform_reports_history ON service.platform_reports (reporter, id);
CREATE INDEX platform_reports_queue ON service.platform_reports (status, id);

-- A single revision covers both account filters and reading choices. Changing
-- either invalidates stale settings forms in other tabs.
CREATE TABLE service.moderation_safety (
    actor text PRIMARY KEY,
    revision uuid NOT NULL,
    muted text[] NOT NULL CHECK (cardinality(muted) <= 500 AND actor <> ALL(muted)),
    blocked text[] NOT NULL CHECK (cardinality(blocked) <= 500 AND actor <> ALL(blocked)),
    words text[] NOT NULL CHECK (cardinality(words) <= 100),
    content text NOT NULL CHECK (content IN ('show', 'warn', 'hide')),
    spoilers text NOT NULL CHECK (spoilers IN ('warn', 'hide'))
);
