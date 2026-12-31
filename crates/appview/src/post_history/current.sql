-- A reply, edit or image must still refer to the current, unique placement.
-- Check ambiguity before hiding placements or matching the admission pin.
WITH candidates AS (
    SELECT 1 AS step, true AS chosen, admission_uri AS uri, admission_cid AS cid,
           post_uri, post_cid, author, epoch, place_seq, NOT withheld AS linked,
           npc_grant, roll_prompt, requested_by, roll
    FROM (
        SELECT p.*, count(*) OVER () AS exact_placements FROM projection.scene_posts p
        WHERE p.world_did = $2 AND p.scene = $3 AND p.post_uri = $6 AND p.post_cid = $7
    ) placed
    WHERE exact_placements = 1 AND CASE WHEN $4::text IS NOT NULL THEN admission_uri = $4 AND admission_cid = $5
        -- A reply will carry only the post pin. If another place ever
        -- admitted this version, the reply cannot identify its target.
        ELSE NOT EXISTS (
            SELECT FROM projection.admissions a
            WHERE a.world_did = $2 AND a.scene = $3 AND a.post_uri = $6 AND a.post_cid = $7
              AND (a.epoch, a.place_seq) <> (placed.epoch, placed.place_seq)
        ) END
)
