, subscriptions AS (
    SELECT world, scene, following, level FROM service.inbox_subscriptions sub
    WHERE actor = $1 AND (scene = '' OR EXISTS (
        SELECT FROM visible_scenes s WHERE s.world_did = sub.world AND s.rkey = sub.scene
    ))
), candidates AS (
    -- An unadmitted post can nominate a World for inspection, not establish play.
    SELECT record->>'world' AS world FROM projection.posts
    WHERE author = $1 AND jsonb_typeof(record->'world') = 'string'
    UNION SELECT world FROM subscriptions WHERE following
), safety AS MATERIALIZED (
    -- Match the reader's normalize().toLowerCase(), independent of the database locale.
    SELECT blocked, muted, ARRAY(
        SELECT lower(normalize(word, NFC) COLLATE pg_unicode_fast) FROM unnest(words) word
    ) AS words FROM service.moderation_safety WHERE actor = $1
), pins AS MATERIALIZED (
    -- Check both sides of a reply against the same visible placements. Keep
    -- excerpts here rather than copying entire posts into the work table.
    SELECT p.world_did, p.scene, p.post_uri, p.post_cid, p.author, p.rev,
           p.admission_uri, p.admission_cid, p.epoch, p.place_seq, p.title,
           p.record#>>'{reply,uri}' AS parent_uri, p.record#>>'{reply,cid}' AS parent_cid,
           left(p.record->>'body', 240) AS excerpt, p.record->>'createdAt' AS created_at
    FROM candidates c JOIN projection.world_dids w ON w.did = c.world
    -- OFFSET 0 keeps PostgreSQL from flattening this join and ranking
    -- the entire network once per candidate. Each World has its own places.
    JOIN LATERAL (
        SELECT * FROM visible_posts WHERE world_did = c.world OFFSET 0
    ) p ON true
    LEFT JOIN safety ON true
    -- Keep full text out of pins. OFFSET 0 prevents repeating normalization for each muted word.
    LEFT JOIN LATERAL (
        SELECT lower(normalize(p.record->>'body', NFC) COLLATE pg_unicode_fast) AS body,
               lower(normalize(p.title, NFC) COLLATE pg_unicode_fast) AS title
        WHERE p.author <> $1 AND cardinality(safety.words) > 0 OFFSET 0
    ) folded ON true
    WHERE NOT EXISTS (
        SELECT FROM service.public_post_cutoff WHERE world = c.world AND reads_restricted
    ) AND (p.author = $1 OR (
        (c.world = ANY(safety.blocked) OR c.world = ANY(safety.muted)) IS NOT TRUE
        AND (p.author = ANY(safety.blocked) OR p.author = ANY(safety.muted)) IS NOT TRUE
        AND NOT EXISTS (
            SELECT FROM unnest(safety.words) word
            WHERE strpos(folded.body, word) > 0 OR strpos(folded.title, word) > 0
        )
    ))
), own AS (
    -- Keep only pins. Neither a cast entry nor an unadmitted edit establishes play.
    SELECT DISTINCT world_did, scene, post_uri, post_cid FROM pins WHERE author = $1
), targets AS (
    SELECT world_did, bool_or(player) AS player FROM (
        SELECT world_did, true AS player FROM own
        UNION ALL SELECT world, false FROM subscriptions WHERE following
    ) sources GROUP BY world_did
), eligible AS (
    -- Rank once across all Worlds. Capping Worlds first could drop the newest reply.
    SELECT t.world_did AS world, t.player,
           p.rev, p.admission_uri, p.admission_cid, p.scene, p.author, p.post_uri, p.post_cid,
           p.epoch, p.place_seq, p.title,
           p.excerpt, p.created_at,
           own.post_uri IS NOT NULL AS reply, choice.level, sub.level AS level_override,
           coalesce(sub.following, false) AS following
    FROM targets t
    JOIN pins p ON p.world_did = t.world_did
    LEFT JOIN service.inbox_preferences prefs ON prefs.actor = $1
    LEFT JOIN subscriptions base ON base.world = t.world_did AND base.scene = ''
    LEFT JOIN subscriptions sub ON sub.world = t.world_did AND sub.scene = p.scene
    LEFT JOIN own ON own.world_did = t.world_did AND own.scene = p.scene
        AND own.post_uri = p.parent_uri AND own.post_cid = p.parent_cid
    CROSS JOIN LATERAL (
        SELECT coalesce(sub.level, base.level, CASE WHEN t.player THEN prefs.player ELSE prefs.watching END, 'all') AS level
    ) choice
    WHERE p.author <> $1 AND (t.player OR base.following OR sub.following)
      AND (choice.level = 'all' OR (choice.level = 'replies' AND own.post_uri IS NOT NULL))
    ORDER BY p.rev DESC, p.admission_uri COLLATE "C" DESC LIMIT 500
), events AS (
    -- Scope the opaque ID to this actor and exact placement, not a row number
    -- or the current post at the same address. No private sequence in cursors.
    SELECT encode(sha256(convert_to(jsonb_build_array($1::text, admission_uri, admission_cid)::text, 'UTF8')), 'hex') AS id,
           eligible.*
    FROM eligible
)
