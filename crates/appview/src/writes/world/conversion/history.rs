//! Install a permanent read restriction only after the signed World records
//! match. No projection lock spans a service call. Recheck before confirmation.

use atproto_dasl::compute_cid_from_json;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use atproto_record::tid::Tid;
use futures::TryStreamExt as _;
use motet_lexicons::{
    Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_post::Post, at_motet_pilot_scene::Scene,
};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};

use crate::outbox::cutoff::{StartedClosing, history_matches};

async fn lock_index(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<()> {
    // apply_batch locks the same singleton FOR UPDATE before writing any rows.
    sqlx::query("SELECT FROM projection.meta WHERE version = $1 FOR SHARE")
        .bind(crate::projection::PROJECTION_VERSION)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Row {
    collection: String,
    cid: String,
    record: Value,
    post: Option<Value>,
    withdrawn: bool,
}

pub(in crate::writes::world) fn valid(collection: &str, body: &Value, cid: &str) -> bool {
    body.get("$type").and_then(Value::as_str) == Some(collection)
        && compute_cid_from_json(body).is_ok_and(|computed| computed.to_string() == cid)
        && motet_lexicons::catalog()
            .is_ok_and(|catalog| validate_record(collection, body, catalog, ValidateFlags::empty()).is_ok())
}

impl Row {
    fn matches(&self, world: &str) -> bool {
        if !valid(&self.collection, &self.record, &self.cid) {
            return false;
        }
        if self.collection == Scene::NSID {
            return matches!(
                self.record.get("state").and_then(Value::as_str),
                Some("open" | "planned" | "closed")
            ) && self
                .record
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|title| title.len() <= 1200);
        }
        if self.collection != Admission::NSID {
            return true;
        }
        let Some((repo, key)) = self
            .record
            .pointer("/post/uri")
            .and_then(Value::as_str)
            .and_then(|uri| uri.strip_prefix("at://"))
            .and_then(|uri| uri.split_once("/at.motet.pilot.post/"))
        else {
            return false;
        };
        if repo == world || self.record.get("author").and_then(Value::as_str) != Some(repo) || Tid::decode(key).is_err()
        {
            return false;
        }
        // A missing author version can be a late Tap event. Only an observed
        // withdrawal or an exact World closing can explain its absence.
        self.withdrawn
            || self.post.as_ref().is_some_and(|post| {
                matches!(
                    post.get("register").and_then(Value::as_str),
                    Some("in-character" | "out-of-character")
                ) && post
                    .get("body")
                    .and_then(Value::as_str)
                    .is_some_and(|text| (1..=65_536).contains(&text.len()))
                    && post.get("memberCharacter").is_none()
                    && post.get("world").and_then(Value::as_str) == Some(world)
                    && post.get("scene") == self.record.get("scene")
                    && post.get("previousAdmission") == self.record.get("previousAdmission")
                    && self
                        .record
                        .pointer("/post/cid")
                        .and_then(Value::as_str)
                        .is_some_and(|cid| valid(Post::NSID, post, cid))
            })
    }
}

async fn checked_bodies(tx: &mut Transaction<'_, Postgres>, world: &str, count: usize) -> sqlx::Result<bool> {
    let mut rows = sqlx::query_as::<_, Row>(include_str!("bodies.sql"))
        .bind(world)
        .fetch(&mut **tx);
    let mut seen = 0;
    while let Some(row) = rows.try_next().await? {
        if !row.matches(world) {
            return Ok(false);
        }
        seen += 1;
    }
    Ok(seen == count)
}

/// Refuse known gaps before reserving the cutoff. The tenor does not retain
/// author bodies. Late deliveries and further decisions still need the exact
/// frozen comparison in `restrict`.
pub(super) async fn ready(pool: &PgPool, world: &str) -> sqlx::Result<bool> {
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?;
    let ready = complete_bodies(&mut tx, world).await?;
    tx.commit().await?;
    Ok(ready)
}

// A restore can replay every World record yet be missing a player's post.
// Compare the bodies in this projection, not just the pins stored at cutoff.
async fn complete_bodies(tx: &mut Transaction<'_, Postgres>, world: &str) -> sqlx::Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT FROM projection.records WHERE did = $1 AND cid IS NOT NULL
              AND collection IN ('at.motet.pilot.scene', 'at.motet.pilot.admission', 'at.motet.pilot.closing')
            LIMIT 2049
         ) live",
    )
    .bind(world)
    .fetch_one(&mut **tx)
    .await?;
    match usize::try_from(count) {
        Ok(size @ 0..=2048) => checked_bodies(tx, world, size).await,
        _ => Ok(false),
    }
}

pub(super) async fn restrict(
    pool: &PgPool,
    receipt: &StartedClosing,
    head: &str,
    records: &Value,
) -> sqlx::Result<bool> {
    let world = receipt.world.as_str();
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE service.public_read_epoch SET epoch = epoch + 1 RETURNING epoch")
        .fetch_one(&mut *tx)
        .await?;
    lock_index(&mut tx).await?;
    let installed = sqlx::query(
        "UPDATE service.public_post_cutoff SET reads_restricted = true, frozen_cid = $3, frozen_records = $4,
             frozen_revs = coalesce(frozen_revs, (SELECT jsonb_object_agg(uri, rev) FROM projection.records
                WHERE did = $1 AND uri IN (SELECT jsonb_object_keys($4::jsonb))), '{}')
         WHERE world = $1 AND started = $2 AND (NOT reads_restricted OR (frozen_cid = $3 AND frozen_records = $4))",
    )
    .bind(world)
    .bind(receipt.evidence())
    .bind(head)
    .bind(records)
    .execute(&mut *tx)
    .await?;
    let Some(map) = records.as_object() else {
        return Ok(false);
    };
    if installed.rows_affected() != 1
        || !history_matches(&mut tx, world).await?
        || !checked_bodies(&mut tx, world, map.len()).await?
    {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

/// The tenor can already be private after losing the finish acknowledgement.
/// No reader may infer completion from that alone or from public settings.
pub(super) async fn completion(pool: &PgPool, receipt: &StartedClosing, head: &str) -> sqlx::Result<Option<bool>> {
    let mut tx = pool.begin().await?;
    lock_index(&mut tx).await?;
    let status = sqlx::query_scalar(
        "SELECT converted FROM service.public_post_cutoff WHERE world = $1 AND started = $2 AND frozen_cid = $3",
    )
    .bind(receipt.world.as_str())
    .bind(receipt.evidence())
    .bind(head)
    .fetch_optional(&mut *tx)
    .await?;
    let world = receipt.world.as_str();
    if status.is_none() || !history_matches(&mut tx, world).await? || !complete_bodies(&mut tx, world).await? {
        return Ok(None);
    }
    tx.commit().await?;
    Ok(status)
}

pub(super) async fn confirm(pool: &PgPool, receipt: &StartedClosing, head: &str) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    lock_index(&mut tx).await?;
    let world = receipt.world.as_str();
    if !history_matches(&mut tx, world).await? || !complete_bodies(&mut tx, world).await? {
        return Ok(false);
    }
    let result = sqlx::query(
        "UPDATE service.public_post_cutoff SET converted = true WHERE world = $1 AND started = $2 AND frozen_cid = $3",
    )
    .bind(receipt.world.as_str())
    .bind(receipt.evidence())
    .bind(head)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(result.rows_affected() == 1)
}
