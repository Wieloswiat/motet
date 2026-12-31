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
), safe_versions AS NOT MATERIALIZED (
    -- A correction can drop a link to a restricted World. Check the original
    -- mention or reply and each step back to the version it answered.
    SELECT v.uri, v.cid, v.record
    FROM readable_versions v LEFT JOIN safety ON true
    LEFT JOIN LATERAL (
        SELECT lower(normalize(v.record->>'body', NFC) COLLATE pg_unicode_fast) AS body,
               ARRAY(SELECT lower(normalize(image->>'alt', NFC) COLLATE pg_unicode_fast)
                     FROM jsonb_array_elements(CASE WHEN jsonb_typeof(v.record->'images') = 'array'
                                                   THEN v.record->'images' END) image LIMIT 4) AS descriptions
        WHERE cardinality(safety.words) > 0 OFFSET 0
    ) folded ON true
    WHERE v.record->>'$type' = 'at.motet.pilot.post' AND NOT (v.record ? 'labels')
      AND jsonb_typeof(v.record->'body') = 'string' AND octet_length(v.record->>'body') BETWEEN 1 AND 65536
      AND CASE WHEN jsonb_typeof(v.record->'images') = 'array' THEN jsonb_array_length(v.record->'images') BETWEEN 1 AND 4
               ELSE NOT (v.record ? 'images') END
      AND v.record->>'register' IN ('in-character', 'out-of-character')
      AND NOT EXISTS (
          SELECT FROM unnest(safety.words) word
          WHERE strpos(folded.body, word) > 0
             OR EXISTS (SELECT FROM unnest(folded.descriptions) alt WHERE strpos(alt, word) > 0)
      )
), pins AS MATERIALIZED (
    -- Check both sides of a reply against the same visible placements. Keep
    -- excerpts here rather than copying entire posts into the work table.
    SELECT p.world_did, p.scene, p.post_uri, p.post_cid, p.author, p.rev,
           p.original_admission_uri AS admission_uri, p.original_admission_cid AS admission_cid,
           p.epoch, p.place_seq, p.title, p.original_post_cid,
           CASE WHEN jsonb_typeof(p.record#>'{reply,uri}') = 'string' THEN p.record#>>'{reply,uri}' END AS parent_uri,
           CASE WHEN jsonb_typeof(p.record#>'{reply,cid}') = 'string' THEN p.record#>>'{reply,cid}' END AS parent_cid,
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
               lower(normalize(p.title, NFC) COLLATE pg_unicode_fast) AS title,
               ARRAY(SELECT lower(normalize(image->>'alt', NFC) COLLATE pg_unicode_fast)
                     FROM jsonb_array_elements(CASE WHEN jsonb_typeof(p.record->'images') = 'array'
                                                   THEN p.record->'images' END) image LIMIT 4) AS descriptions
        WHERE p.author <> $1 AND cardinality(safety.words) > 0 OFFSET 0
    ) folded ON true
    WHERE NOT EXISTS (
        SELECT FROM service.public_post_cutoff WHERE world = c.world AND reads_restricted
    ) AND NOT EXISTS (
        SELECT FROM service.moderation_safety WHERE actor = c.world AND $1 = ANY(blocked)
    ) AND (p.author = $1 OR (
        (c.world = ANY(safety.blocked) OR c.world = ANY(safety.muted)) IS NOT TRUE
        AND (p.author = ANY(safety.blocked) OR p.author = ANY(safety.muted)) IS NOT TRUE
        AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = p.author AND $1 = ANY(blocked))
        AND NOT EXISTS (
            SELECT FROM unnest(safety.words) word
            WHERE strpos(folded.body, word) > 0 OR strpos(folded.title, word) > 0
               OR EXISTS (SELECT FROM unnest(folded.descriptions) alt WHERE strpos(alt, word) > 0)
        )
    ))
), own AS (
    -- Keep only pins. Neither a cast entry nor an unadmitted edit establishes play.
    SELECT world_did, scene, epoch, place_seq, post_uri FROM pins WHERE author = $1
), replies AS MATERIALIZED (
    -- An edit cannot turn an ordinary post into a reply or redirect one.
    SELECT p.world_did, p.scene, p.parent_uri, p.parent_cid, p.rev, p.admission_uri
    FROM pins p
    WHERE p.author <> $1 AND p.parent_uri IS NOT NULL AND p.parent_cid IS NOT NULL
      AND (p.original_post_cid = p.post_cid OR EXISTS (
          SELECT FROM safe_versions v
          WHERE v.uri = p.post_uri AND v.cid = p.original_post_cid
            AND v.record->'world' = to_jsonb(p.world_did) AND v.record->'scene' = to_jsonb(p.scene)
            AND v.record#>'{reply,uri}' = to_jsonb(p.parent_uri) AND v.record#>'{reply,cid}' = to_jsonb(p.parent_cid)
      ))
), addressed AS MATERIALIZED (
    -- IS TRUE lets PostgreSQL hash the reply pins instead of scanning
    -- the replies again for every place the reader has written in.
    SELECT o.* FROM own o WHERE (o.world_did, o.scene, o.post_uri) IN (
        SELECT world_did, scene, parent_uri FROM replies
    ) IS TRUE
), decisions AS (
    -- Test ambiguity before filtering. A second place, even a hidden one,
    -- is different from the same words returning to a single place.
    SELECT a.*, min(epoch) OVER pin = max(epoch) OVER pin
            AND min(place_seq) OVER pin = max(place_seq) OVER pin AS unique_place
    FROM (SELECT DISTINCT world_did FROM addressed) w
    JOIN LATERAL (SELECT * FROM projection.admissions WHERE world_did = w.world_did OFFSET 0) a ON true
    WINDOW pin AS (PARTITION BY a.world_did, a.scene, a.post_uri, a.post_cid)
), ordered AS (
    -- Walk each addressed place once, not once per reply. As in postHistory,
    -- rank before joining the bodies and stop at 65 World decisions.
    SELECT a.*, o.post_uri AS target_uri, row_number() OVER (
        PARTITION BY a.world_did, a.scene, a.epoch, a.place_seq ORDER BY a.rev DESC, a.uri COLLATE "C" DESC
    ) AS step
    FROM decisions a JOIN addressed o USING (world_did, scene, epoch, place_seq)
), history AS (
    SELECT a.*, lag(d.record->'replaces') OVER place AS replaces,
           lag(d.record->'previousAdmission') OVER place AS previous_pin,
           lag(v.record->'previousAdmission') OVER place AS previous_body,
           (a.post_uri = a.target_uri AND a.author = $1 AND NOT a.labeled
            AND d.record->>'$type' = 'at.motet.pilot.admission'
            AND v.record->'world' = to_jsonb(a.world_did) AND v.record->'scene' = to_jsonb(a.scene)
            AND NOT EXISTS (
                SELECT FROM projection.closings x WHERE x.world_did = a.world_did AND x.scene = a.scene
                  AND x.admission_uri = a.uri AND x.admission_cid = a.cid
                  AND x.post_uri = a.post_uri AND x.post_cid = a.post_cid
                  AND x.place->'epoch' = to_jsonb(a.epoch) AND x.place->'seq' = to_jsonb(a.place_seq)
            )) IS TRUE AS visible
    FROM ordered a
    LEFT JOIN projection.records d ON d.uri = a.uri AND d.cid = a.cid
    LEFT JOIN safe_versions v ON v.uri = a.post_uri AND v.cid = a.post_cid
    WHERE a.step <= 65
    WINDOW place AS (PARTITION BY a.world_did, a.scene, a.epoch, a.place_seq ORDER BY a.step)
), checked AS (
    -- Any missing body, safety denial or broken link stops this branch.
    -- Legacy edits omit previousAdmission from both records.
    SELECT world_did, scene, post_uri, post_cid, rev, uri, unique_place,
           bool_and((visible AND (step = 1 OR (
               replaces = to_jsonb(post_cid) AND (
                   (previous_pin IS NULL AND previous_body IS NULL) OR
                   (previous_pin = jsonb_build_object('uri', uri, 'cid', cid) AND previous_body = previous_pin)
               )
           ))) IS TRUE) OVER (PARTITION BY world_did, scene, epoch, place_seq ORDER BY step) AS readable
    FROM history
), timeline AS (
    -- Compare admissions in World order. A later approval of a pending
    -- draft cannot retroactively make an earlier message a direct reply.
    SELECT world_did, scene, post_uri, post_cid, rev, uri, true AS target FROM checked WHERE unique_place AND readable
    UNION ALL
    SELECT world_did, scene, parent_uri, parent_cid, rev, admission_uri, false FROM replies
), direct AS (
    SELECT uri FROM (
        SELECT uri, target, bool_or(target) OVER (
            PARTITION BY world_did, scene, post_uri, post_cid ORDER BY rev, uri COLLATE "C"
        ) AS answered
        FROM timeline
    ) t WHERE NOT target AND answered
), incoming AS (
    -- Resolve the Inbox role once per post, not once for each preference check.
    SELECT p.*, p.world_did IN (SELECT world_did FROM own) AS player,
           p.admission_uri IN (SELECT uri FROM direct) AS reply
    FROM pins p WHERE p.author <> $1 OFFSET 0
), eligible AS (
    -- Rank once across all Worlds. Capping Worlds first could drop the newest reply.
    SELECT p.world_did AS world, p.player,
           p.rev, p.admission_uri, p.admission_cid, p.scene, p.author, p.post_uri, p.post_cid,
           p.epoch, p.place_seq, p.title,
           p.excerpt, p.created_at, p.original_post_cid,
           p.reply, choice.level, sub.level AS level_override,
           coalesce(sub.following, false) AS following
    FROM incoming p
    LEFT JOIN service.inbox_preferences prefs ON prefs.actor = $1
    LEFT JOIN subscriptions base ON base.world = p.world_did AND base.scene = ''
    LEFT JOIN subscriptions sub ON sub.world = p.world_did AND sub.scene = p.scene
    CROSS JOIN LATERAL (
        SELECT coalesce(sub.level, base.level, CASE WHEN p.player THEN prefs.player ELSE prefs.watching END, 'all') AS level
    ) choice
    WHERE (p.player OR base.following OR sub.following)
      AND (choice.level = 'all' OR (choice.level = 'replies' AND p.reply))
    ORDER BY p.rev DESC, p.admission_uri COLLATE "C" DESC LIMIT 500
), events AS (
    -- Scope the opaque ID to this actor and exact placement, not a row number
    -- or the current post at the same address. No private sequence in cursors.
    SELECT encode(sha256(convert_to(jsonb_build_array($1::text, admission_uri, admission_cid)::text, 'UTF8')), 'hex') AS id,
           eligible.*
    FROM eligible
)
