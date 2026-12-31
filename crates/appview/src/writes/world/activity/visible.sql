-- Drive exact record lookups from the bounded reply, not the directory or a
-- scan of the World's scenes. Keep one verdict per item in its original order.
WITH safety AS MATERIALIZED (
    SELECT blocked, muted, ARRAY(
        SELECT lower(normalize(word, NFC) COLLATE pg_unicode_fast) FROM unnest(words) word
    ) AS words FROM service.moderation_safety WHERE actor = $1
), candidates AS (
    SELECT ord, item->>'world' AS world, item->>'worldName' AS name,
           item->>'scene' AS scene, item->>'sceneCid' AS cid, item->'title' AS title,
           lower(normalize(item->>'title', NFC) COLLATE pg_unicode_fast) AS folded_title
    FROM jsonb_array_elements($2::jsonb) WITH ORDINALITY AS page(item, ord)
)
SELECT EXISTS (
    -- This tenor hosts legacy groups. As in public_world_meta, never fall
    -- back to an old legacy profile under a beta declaration.
    SELECT FROM projection.records d
    JOIN projection.space_records p ON p.did = d.did AND p.space = 'at:space/' || d.did || '/group.opensocial.meta/self'
        AND p.collection = 'group.opensocial.profile' AND p.rkey = 'self' AND p.cid IS NOT NULL
    LEFT JOIN projection.accounts a ON a.did = d.did
    LEFT JOIN projection.records c ON c.uri = 'at://' || d.did || '/at.motet.pilot.worldConfig/self'
    LEFT JOIN safety ON true
    WHERE d.uri = 'at://' || i.world || '/group.opensocial.declaration/self'
      AND d.did = i.world AND d.collection = 'group.opensocial.declaration' AND d.rkey = 'self' AND d.cid IS NOT NULL
      AND d.record->>'$type' = d.collection AND NOT (d.record ? 'labels')
      AND d.record->>'meta' IN (p.space, 'at://' || d.did || '/space/group.opensocial.meta/self')
      AND NOT EXISTS (
          SELECT FROM projection.records b WHERE b.uri = 'at://' || d.did || '/org.atgrp.declaration/self'
            AND b.cid IS NOT NULL
      )
      AND p.record->>'$type' = p.collection AND NOT (p.record ? 'labels')
      AND p.record->>'joinPolicy' IN ('open', 'invite', 'approval')
      AND jsonb_typeof(p.record->'displayName') = 'string' AND octet_length(p.record->>'displayName') BETWEEN 1 AND 640
      AND (i.name IS NULL OR p.record->>'displayName' = i.name)
      AND (c.cid IS NULL OR (
          c.record->>'$type' = 'at.motet.pilot.worldConfig' AND NOT (c.record ? 'labels')
          AND c.record->>'profileCid' = p.cid AND jsonb_typeof(c.record->'config') = 'object'
          AND NOT (c.record->'config' ? 'archived')
      ))
      AND a.active IS DISTINCT FROM false
      AND NOT EXISTS (
          -- Activity stops as soon as closing starts, before history becomes restricted.
          SELECT FROM service.public_post_cutoff WHERE world = d.did AND started IS NOT NULL
      )
      AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor = d.did AND $1 = ANY(blocked))
      AND (d.did = ANY(safety.blocked) OR d.did = ANY(safety.muted)) IS NOT TRUE
      AND NOT EXISTS (
          SELECT FROM unnest(safety.words) word
          WHERE strpos(lower(normalize(p.record->>'displayName', NFC) COLLATE pg_unicode_fast), word) > 0
             OR strpos(i.folded_title, word) > 0
      )
      AND (i.scene IS NULL OR EXISTS (
          SELECT FROM projection.scenes s
          WHERE s.uri = 'at://' || d.did || '/at.motet.pilot.scene/' || i.scene
            AND s.world_did = d.did AND s.rkey = i.scene AND s.cid = i.cid
            AND s.record->>'$type' = 'at.motet.pilot.scene' AND NOT (s.record ? 'labels')
            AND s.record->>'state' = 'open' AND s.record->'title' = i.title
            AND s.record->'turnDays' IN ('3'::jsonb, '7'::jsonb, '14'::jsonb)
            AND jsonb_array_length(s.cast_dids) BETWEEN 1 AND 100
            AND s.cast_dids ? $1 AND s.cast_dids ? s.opened_by
      ))
) FROM candidates i ORDER BY i.ord
