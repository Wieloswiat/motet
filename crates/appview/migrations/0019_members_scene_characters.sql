-- Allow up to 100 private character IDs and revisions alongside a full cast.
ALTER TABLE service.members_scene_open_attempts
    DROP CONSTRAINT members_scene_open_attempts_sealed_check,
    ADD CONSTRAINT members_scene_open_attempts_sealed_check CHECK (octet_length(sealed) <= 14336);
