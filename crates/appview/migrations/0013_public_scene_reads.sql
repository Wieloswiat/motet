-- Closing stops new posts, but the history remains public during the drain.
-- Keep the later read restriction outside the rebuildable projection too.
ALTER TABLE service.public_post_cutoff
    ADD COLUMN reads_restricted boolean NOT NULL DEFAULT false
    CHECK (NOT reads_restricted OR started IS NOT NULL);
