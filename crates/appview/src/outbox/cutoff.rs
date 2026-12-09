//! Local AppView fence, not confirmation that a World conversion is complete.
//!
//! Only cooperating AppViews on this service database observe the fence. A
//! strict cutoff still needs older or disconnected servers fenced separately.

use std::fmt;

use atproto_dasl::Cid;
use atproto_record::tid::Tid;
use motet_rules::Did;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};

/// Start receipt fields supplied by trusted server code.
///
/// Constructing this value does not verify its provenance; it is not a request
/// DTO. The public head is the starting head, not the final frozen history.
pub struct StartedClosing {
    pub world: Did,
    pub actor: Did,
    pub op: String,
    pub expected_revision: u64,
    pub revision: u64,
    pub initial_public_cid: Cid,
    pub initial_public_data: Cid,
    pub initial_public_rev: Tid,
    pub publication_before: u64,
}

impl fmt::Debug for StartedClosing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartedClosing")
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// First install and identical replays succeed. A different receipt cannot
/// supersede the installed one or reopen the public path.
#[derive(Debug, PartialEq, Eq)]
pub enum CloseResult {
    Closed,
    Replayed,
    Conflict,
}

/// Install the monotone fence for this PostgreSQL service. Only call this
/// after verifying the authoritative World writer's receipt.
pub async fn close(pool: &PgPool, receipt: &StartedClosing) -> sqlx::Result<CloseResult> {
    if receipt.expected_revision != 0
        || receipt.revision != 1
        || atproto_record::record_key::check_record_key(&receipt.op).is_err()
    {
        return Ok(CloseResult::Conflict);
    }
    let evidence = json!({
        "actor": receipt.actor.as_str(),
        "op": receipt.op,
        "expected_revision": receipt.expected_revision,
        "revision": receipt.revision,
        "initial_public_cid": receipt.initial_public_cid.to_string(),
        "initial_public_data": receipt.initial_public_data.to_string(),
        "initial_public_rev": receipt.initial_public_rev.encode(),
        "publication_before": receipt.publication_before,
    });
    let mut tx = pool.begin().await?;
    let stored = sqlx::query(
        "INSERT INTO service.public_post_cutoff AS gate (world, started) VALUES ($1, $2) \
         ON CONFLICT (world) DO UPDATE SET started = EXCLUDED.started WHERE gate.started IS NULL",
    )
    .bind(receipt.world.as_str())
    .bind(&evidence)
    .execute(&mut *tx)
    .await?;
    let result = if stored.rows_affected() == 1 {
        CloseResult::Closed
    } else {
        let prior: Value = sqlx::query_scalar("SELECT started FROM service.public_post_cutoff WHERE world = $1")
            .bind(receipt.world.as_str())
            .fetch_one(&mut *tx)
            .await?;
        if prior == evidence {
            CloseResult::Replayed
        } else {
            CloseResult::Conflict
        }
    };
    tx.commit().await?;
    Ok(result)
}

pub(super) async fn lock_open(tx: &mut Transaction<'_, Postgres>, world: &str) -> sqlx::Result<bool> {
    // A close and the first enqueue can both create the row. The second read
    // must use a separate statement so it sees a concurrent insert's result.
    let lock = "SELECT started IS NULL FROM service.public_post_cutoff WHERE world = $1 FOR SHARE";
    if let Some(open) = sqlx::query_scalar(lock).bind(world).fetch_optional(&mut **tx).await? {
        return Ok(open);
    }
    sqlx::query("INSERT INTO service.public_post_cutoff (world) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(world)
        .execute(&mut **tx)
        .await?;
    sqlx::query_scalar(lock).bind(world).fetch_one(&mut **tx).await
}

pub(crate) async fn is_closed(pool: &PgPool, world: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = $1 AND started IS NOT NULL)",
    )
    .bind(world)
    .fetch_one(pool)
    .await
}
