-- Service state survives dropping and rebuilding every projection. An open
-- row also gives enqueue, dispatch and first close the same row to lock.
CREATE TABLE service.public_post_cutoff (
    world text PRIMARY KEY,
    started jsonb CHECK (jsonb_typeof(started) = 'object')
);
