, selected AS (
    SELECT id FROM events WHERE $2::text IS NULL OR id = $2
), marked AS (
    INSERT INTO service.inbox_reads (actor, id)
    SELECT $1, id FROM selected WHERE $3::boolean
    ON CONFLICT DO NOTHING
), unmarked AS (
    DELETE FROM service.inbox_reads r USING selected s WHERE NOT $3 AND r.actor = $1 AND r.id = s.id
)
SELECT EXISTS (SELECT FROM selected), ARRAY(SELECT DISTINCT world FROM events), ARRAY(SELECT DISTINCT author FROM events),
   stamp, frontier FROM checkpoint
