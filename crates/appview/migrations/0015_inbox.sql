-- Only store the reader's choices. Public event bodies, visibility and roles
-- come from the current projections. Rebuilding them must not deliver mail.
CREATE TABLE service.inbox_preferences (
    actor text PRIMARY KEY,
    player text NOT NULL DEFAULT 'all' CHECK (player IN ('all', 'replies', 'mute')),
    watching text NOT NULL DEFAULT 'all' CHECK (watching IN ('all', 'replies', 'mute')),
    email text NOT NULL DEFAULT 'off' CHECK (email IN ('off', 'now', 'daily', 'weekly')),
    push boolean NOT NULL DEFAULT false,
    time_zone text NOT NULL DEFAULT 'UTC',
    quiet_start text,
    quiet_end text,
    CHECK ((quiet_start IS NULL) = (quiet_end IS NULL)),
    CHECK (quiet_start <> quiet_end)
);

CREATE TABLE service.inbox_subscriptions (
    actor text NOT NULL REFERENCES service.inbox_preferences ON DELETE CASCADE,
    world text NOT NULL,
    -- An empty scene denotes the whole World, never a scene record key.
    scene text NOT NULL,
    following boolean NOT NULL,
    level text CHECK (level IN ('all', 'replies', 'mute')),
    CHECK (following OR level IS NOT NULL),
    PRIMARY KEY (actor, world, scene)
);

-- Do not infer read state from a watermark: out-of-order admissions or
-- previously muted posts can become visible below it.
CREATE TABLE service.inbox_reads (
    actor text NOT NULL,
    id text NOT NULL,
    PRIMARY KEY (actor, id)
);
