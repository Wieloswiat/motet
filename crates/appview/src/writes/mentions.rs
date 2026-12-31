//! Public mentions are explicit cast choices, not links parsed out of prose.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use sqlx::PgPool;

use crate::auth;

// Only omission means no mentions. Reject the entire request rather than
// silently dropping a bad recipient or publishing a different list.
pub(super) fn decode<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<String>>, D::Error> {
    let recipients = Vec::<String>::deserialize(deserializer)?;
    if !valid(&recipients) {
        return Err(serde::de::Error::custom("invalid mention recipients"));
    }
    Ok(Some(recipients))
}

fn valid(recipients: &[impl AsRef<str>]) -> bool {
    (1..=8).contains(&recipients.len())
        && recipients.iter().enumerate().all(|(index, did)| {
            auth::valid_player_did(did.as_ref())
                && !recipients
                    .iter()
                    .take(index)
                    .any(|other| other.as_ref() == did.as_ref())
        })
}

// The host checks the live cast separately. Never consult another player's
// notification choices here: a refusal could reveal them to the author.
pub(super) async fn allowed(
    pool: &PgPool,
    actor: &str,
    world: &str,
    scene: &str,
    mentions: &Value,
) -> sqlx::Result<bool> {
    if !Vec::<&str>::deserialize(mentions).is_ok_and(|recipients| valid(&recipients)) {
        return Ok(false);
    }
    sqlx::query_scalar(
        r"SELECT EXISTS (
            SELECT FROM projection.scenes s JOIN projection.world_dids w ON w.did = s.world_did
            LEFT JOIN service.moderation_safety safety ON safety.actor = $1
            WHERE s.world_did = $2 AND s.rkey = $3 AND s.record->>'state' = 'open'
              AND s.record->>'$type' = 'at.motet.pilot.scene' AND NOT (s.record ? 'labels')
              AND s.cast_dids ? $1 AND s.cast_dids @> $4::jsonb
              AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $2 AND started IS NOT NULL)
              AND NOT ($4 ? $1)
              AND NOT EXISTS (
                  SELECT FROM (SELECT jsonb_array_elements_text($4) AS did UNION ALL SELECT $1 UNION ALL SELECT $2) parties
                  LEFT JOIN projection.accounts a USING (did)
                  WHERE a.active = false OR did = ANY(safety.blocked) OR did = ANY(safety.muted)
              )
        )",
    )
    .bind(actor)
    .bind(world)
    .bind(scene)
    .bind(mentions)
    .fetch_one(pool)
    .await
}
