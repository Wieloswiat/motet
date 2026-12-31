//! Public World information comes from the current, anonymously read meta snapshot.

use motet_lexicons::at_motet_pilot_querydefs::World;
use motet_lexicons::at_motet_pilot_worlddefs::Details;
use serde_json::Map;

// Keep the gate, Space profile and configuration in a single statement for all
// readers. A new profile can arrive before or after its public configuration.
// A beta declaration does not inherit legacy join settings.
macro_rules! with_worlds {
    ($query:expr) => {
        concat!(
            r#"WITH worlds AS (
                SELECT w.did, a.handle, cutoff.world IS NOT NULL AS restricted,
                    p.record->>'displayName' AS display_name,
                    CASE WHEN jsonb_typeof(p.record->'description') = 'string'
                              AND octet_length(p.record->>'description') <= 8000
                         THEN p.record->>'description' END AS description,
                    CASE WHEN p.collection = 'group.opensocial.profile' THEN p.record->>'joinPolicy' END AS join_policy,
                    c.record->'config' AS config
                FROM projection.world_dids w
                LEFT JOIN projection.accounts a ON a.did = w.did
                LEFT JOIN service.public_post_cutoff cutoff ON cutoff.world = w.did AND cutoff.reads_restricted
                LEFT JOIN projection.public_world_meta m ON m.did = w.did AND cutoff.world IS NULL
                LEFT JOIN projection.space_records p ON p.space = m.space AND p.did = w.did AND p.rkey = 'self'
                    AND p.collection = m.profile AND p.cid IS NOT NULL AND p.record->>'$type' = m.profile
                    AND NOT (p.record ? 'labels')
                    AND jsonb_typeof(p.record->'displayName') = 'string'
                    AND octet_length(p.record->>'displayName') <= 640
                    AND (m.profile = 'org.atgrp.about' OR p.record->>'joinPolicy' IN ('open', 'invite', 'approval'))
                LEFT JOIN projection.records c ON c.uri = 'at://' || w.did || '/at.motet.pilot.worldConfig/self'
                    AND p.collection = 'group.opensocial.profile' AND c.cid IS NOT NULL AND c.did = p.did
                    AND c.collection = 'at.motet.pilot.worldConfig' AND c.rkey = 'self'
                    AND c.record->>'$type' = c.collection AND jsonb_typeof(c.record->'profileCid') = 'string'
                    AND c.record->>'profileCid' = p.cid AND NOT (c.record ? 'labels')
                    AND jsonb_typeof(c.record->'config') = 'object' AND octet_length(c.record::text) <= 98304
            ) "#,
            $query
        )
    };
}

pub(crate) use with_worlds;

// A link to a hidden post must not produce an Inbox item, search hit or
// character appearance that a public reader cannot open. Member history
// supplies its own readable_admissions under the current member check.
macro_rules! with_public_posts {
    ($query:expr) => {
        $crate::world_details::with_worlds!(concat!(
            ", readable_admissions AS NOT MATERIALIZED ( \
                 SELECT v.* FROM projection.admitted_posts v WHERE NOT v.withheld",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/post_history/public_links.sql"
            )),
            ") ",
            $query
        ))
    };
}

pub(crate) use with_public_posts;

#[derive(sqlx::FromRow)]
pub(crate) struct WorldRow {
    did: String,
    handle: Option<String>,
    display_name: Option<String>,
    description: Option<String>,
    join_policy: Option<String>,
    // Decode after fetching. A malformed record must not break every card on the page.
    config: Option<String>,
}

impl From<WorldRow> for World {
    fn from(row: WorldRow) -> Self {
        let mut world = Self {
            did: row.did,
            handle: row.handle,
            display_name: None,
            description: None,
            join_policy: None,
            config: None,
            extra: Map::new(),
        };
        let Some(display_name) = row.display_name else {
            return world;
        };
        if !Details::valid_profile(&display_name, row.description.as_deref()) {
            return world;
        }
        let Some(join_policy) = row.join_policy else {
            // org.atgrp.about has no join policy. Do not invent one from legacy metadata.
            world.display_name = Some(display_name);
            world.description = row.description;
            return world;
        };
        let details = Details {
            display_name,
            join_policy,
            description: row.description,
            config: row.config.and_then(|value| serde_json::from_str(&value).ok()),
            extra: Map::new(),
        };
        // An open group profile alone does not opt a World into joining on Motet.
        // Missing or malformed settings still leave its public name readable.
        if details.config.is_some() && details.valid() {
            world.config = details.config;
        }
        if world.config.is_some() || details.join_policy == "invite" {
            world.join_policy = Some(details.join_policy);
        }
        world.display_name = Some(details.display_name);
        world.description = details.description;
        world
    }
}
