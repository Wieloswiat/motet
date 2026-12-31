//! Projections: the PostgreSQL tables pages are built from.
//!
//! Everything in the `projection` schema is derived from the archive and can
//! be thrown away. There are no projection migrations: a change to
//! `schema.sql` bumps [`PROJECTION_VERSION`], and the AppView rebuilds into a
//! fresh schema from the archive and swaps it in. Service state that can't be
//! rebuilt (the outbox, read positions, sessions) lives in the `service`
//! schema, under ordinary migrations.
//!
//! [`apply`] is the only code that writes projections, and it is the same
//! code for the live indexer and for a rebuild, which is what makes "rebuild
//! gives the same projections" hold by construction rather than by care.
//! Each record keeps the newest repository revision applied, so a late or
//! redelivered event can't roll the display back.

use atproto_space::from_legacy_space_uri;
use motet_lexicons::{
    Record as _, at_motet_pilot_page::Page, at_motet_pilot_post::Post, at_motet_pilot_worldconfig::WorldConfig,
};
use motet_log::Seq;
use sqlx::{Connection, PgConnection, PgPool};

use crate::archive::private::selective::Evidence as SelectiveEvidence;
use crate::archive::private::{
    Locator, PrivateArchiveError, RecordPin, RepoScope, RepoState, SnapshotEvidence, SnapshotHead,
};
use crate::archive::{Archive, ArchiveError, ArchivedBatch};
use crate::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use crate::private_spaces::snapshot::VerifiedSceneRepo;

mod private;
pub(crate) mod private_scene;

pub(crate) use private::selective::{RetentionPermit, RetentionPlan};

/// Bump with any change to `schema.sql` or to what [`apply`] writes.
pub const PROJECTION_VERSION: i32 = 14;

/// The schema the API reads.
pub const LIVE: &str = "projection";
/// Where a rebuild happens before it is swapped in.
const NEXT: &str = "projection_next";

const SCHEMA: &str = include_str!("schema.sql");

#[derive(Debug, thiserror::Error)]
pub enum ProjectionError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    PrivateArchive(#[from] PrivateArchiveError),
    #[error("private projection database operation failed")]
    PrivateDb,
    #[error("private projection does not match the authenticated snapshot history")]
    PrivateState,
    #[error("archive sequence {incoming} does not follow projection watermark {previous:?}")]
    ArchiveOrder { previous: Option<i64>, incoming: Seq },
    #[error("archive segment {seq} has a {action:?} without {missing}")]
    Malformed {
        seq: Seq,
        action: Action,
        missing: &'static str,
    },
}

/// Brings the live projections up to date with the archive.
///
/// Rebuilds them if they are missing or from another [`PROJECTION_VERSION`],
/// otherwise applies whatever the archive holds past the last applied
/// segment (an indexer that stopped between archiving and applying).
pub async fn ensure(pool: &PgPool, archive: &Archive) -> Result<(), ProjectionError> {
    let current: Option<(i32, Option<i64>)> = match sqlx::query_as("SELECT version, archive_seq FROM projection.meta")
        .fetch_optional(pool)
        .await
    {
        Ok(row) => row,
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42P01") => None, // undefined_table
        Err(e) => return Err(e.into()),
    };
    match current {
        Some((version, applied)) if version == PROJECTION_VERSION => {
            check_private_store(pool, archive).await?;
            let from = applied.map_or(0, |s| u64::try_from(s).unwrap_or(0) + 1);
            replay(pool, archive, LIVE, from).await
        }
        _ => rebuild(pool, archive).await,
    }
}

/// Authenticate one previously applied envelope so a live checkpoint cannot
/// mask a missing store or a wrong master. Full validation requires replay.
async fn check_private_store(pool: &PgPool, archive: &Archive) -> Result<(), ProjectionError> {
    let head: Option<(i64, i16, Vec<u8>)> =
        sqlx::query_as("SELECT archive_seq, evidence_format, evidence FROM projection.private_heads LIMIT 1")
            .fetch_optional(pool)
            .await
            .map_err(|_| ProjectionError::PrivateDb)?;
    if let Some((seq, format, locator)) = head {
        let seq = seq.try_into().map_err(|_| ProjectionError::PrivateState)?;
        let locator = Locator::from_bytes(&locator)?;
        let store = archive.private_store().ok_or(ArchiveError::PrivateUnavailable(seq))?;
        match format {
            2 => {
                store.read_evidence(seq, locator).await?;
            }
            3 if matches!(
                store.read_selective(seq, locator).await?.1,
                SelectiveEvidence::AuthorSnapshot(_)
            ) => {}
            _ => return Err(ProjectionError::PrivateState),
        }
    }
    Ok(())
}

/// Rebuilds the projections from the archive and protected evidence.
///
/// Run with ingestion stopped. Readers keep the old tables until the swap;
/// rebuilding never reads private record bodies or keys.
pub async fn rebuild(pool: &PgPool, archive: &Archive) -> Result<(), ProjectionError> {
    create(pool, NEXT).await?;
    replay(pool, archive, NEXT, 0).await?;
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {LIVE} CASCADE; ALTER SCHEMA {NEXT} RENAME TO {LIVE};"
    )))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// A fresh, empty projection schema named `schema`.
async fn create(pool: &PgPool, schema: &'static str) -> Result<(), ProjectionError> {
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema};"
    )))
    .execute(&mut *tx)
    .await?;
    sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO meta (version) VALUES ($1)")
        .bind(PROJECTION_VERSION)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn replay(pool: &PgPool, archive: &Archive, schema: &'static str, from: Seq) -> Result<(), ProjectionError> {
    let mut conn = pool.acquire().await?;
    for (seq, batch) in archive.batches_from(from).await? {
        match batch {
            ArchivedBatch::Public(events) => apply(&mut conn, schema, seq, &events).await?,
            ArchivedBatch::Private(locator) => {
                let store = archive.private_store().ok_or(ArchiveError::PrivateUnavailable(seq))?;
                let (scope, evidence) = store.read_evidence(seq, locator).await?;
                apply_batch(&mut conn, schema, seq, ApplyBatch::Private(&scope, &evidence, locator)).await?;
            }
            ArchivedBatch::Selective(locator) => {
                let store = archive.private_store().ok_or(ArchiveError::PrivateUnavailable(seq))?;
                let (scope, evidence) = store.read_selective(seq, locator).await?;
                apply_batch(
                    &mut conn,
                    schema,
                    seq,
                    ApplyBatch::Selective(&scope, &evidence, locator),
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// Applies one archive segment to the projections in `schema`, atomically
/// with recording that it was applied.
///
/// Refuse both an already-applied position and a gap. The canonical archive,
/// not a retry of the SQL operation, tells catch-up what bytes to apply.
pub async fn apply(
    conn: &mut PgConnection,
    schema: &'static str,
    seq: Seq,
    events: &[Event],
) -> Result<(), ProjectionError> {
    apply_batch(conn, schema, seq, ApplyBatch::Public(events)).await
}

pub(crate) enum ApplyBatch<'a> {
    Public(&'a [Event]),
    Private(&'a RepoScope, &'a SnapshotEvidence, Locator),
    Selective(&'a RepoScope, &'a SelectiveEvidence, Locator),
}

pub(crate) async fn plan_private(
    pool: &PgPool,
    scope: &RepoScope,
    snapshot: &VerifiedSceneRepo,
) -> Result<RepoState, ProjectionError> {
    let mut tx = private_observation(pool).await?;
    let state = private::plan(&mut tx, scope, snapshot).await?;
    tx.commit().await.map_err(|_| ProjectionError::PrivateDb)?;
    Ok(state)
}

pub(crate) async fn plan_author_snapshot(pool: &PgPool, scope: &RepoScope) -> Result<RepoState, ProjectionError> {
    let mut tx = private_observation(pool).await?;
    let state = private::selective::plan_snapshot(&mut tx, scope).await?;
    tx.commit().await.map_err(|_| ProjectionError::PrivateDb)?;
    Ok(state)
}

pub(crate) async fn plan_retention(
    pool: &PgPool,
    scope: &RepoScope,
    pin: RecordPin,
    expected: &SnapshotHead,
) -> Result<RetentionPlan, ProjectionError> {
    let mut tx = private_observation(pool).await?;
    let plan = private::selective::plan_retention(&mut tx, scope, pin, expected).await?;
    tx.commit().await.map_err(|_| ProjectionError::PrivateDb)?;
    Ok(plan)
}

async fn private_observation(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, ProjectionError> {
    let mut tx = pool.begin().await.map_err(|_| ProjectionError::PrivateDb)?;
    sqlx::raw_sql(
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
                   SET LOCAL search_path TO projection; SET LOCAL statement_timeout = '2s'",
    )
    .execute(&mut *tx)
    .await
    .map_err(|_| ProjectionError::PrivateDb)?;
    Ok(tx)
}

pub(crate) async fn apply_batch(
    conn: &mut PgConnection,
    schema: &'static str,
    seq: Seq,
    batch: ApplyBatch<'_>,
) -> Result<(), ProjectionError> {
    let mut tx = conn.begin().await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SET LOCAL search_path TO {schema}")))
        .execute(&mut *tx)
        .await?;
    let previous: Option<i64> = sqlx::query_scalar("SELECT archive_seq FROM meta FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    let bad_order = || ProjectionError::ArchiveOrder {
        previous,
        incoming: seq,
    };
    let position = i64::try_from(seq).map_err(|_| bad_order())?;
    if previous.map_or(Some(0), |value| value.checked_add(1)) != Some(position) {
        return Err(bad_order());
    }
    match batch {
        ApplyBatch::Public(events) => apply_public(&mut tx, seq, position, events).await?,
        ApplyBatch::Private(scope, evidence, locator) => {
            private::apply(&mut tx, position, scope, evidence, locator).await?;
        }
        ApplyBatch::Selective(scope, evidence, locator) => {
            private::selective::apply(&mut tx, position, scope, evidence, locator).await?;
        }
    }
    sqlx::query("UPDATE meta SET archive_seq = $1")
        .bind(position)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn apply_public(
    conn: &mut PgConnection,
    seq: Seq,
    position: i64,
    events: &[Event],
) -> Result<(), ProjectionError> {
    for event in events {
        match event {
            Event::Record(record) => apply_record(conn, seq, position, record).await?,
            Event::SpaceRecord(record) => apply_space_record(conn, seq, record).await?,
            // Account and identity events carry no repo revision. Ordering
            // them against a redelivery is open (Tap's event IDs are the
            // candidate); until then the last one delivered wins.
            Event::Identity { did, handle } => {
                sqlx::query(
                    "INSERT INTO accounts (did, handle) VALUES ($1, $2) \
                     ON CONFLICT (did) DO UPDATE SET handle = excluded.handle",
                )
                .bind(did)
                .bind(handle)
                .execute(&mut *conn)
                .await?;
            }
            Event::Account { did, active, status } => {
                sqlx::query(
                    "INSERT INTO accounts (did, active, status) VALUES ($1, $2, $3) \
                     ON CONFLICT (did) DO UPDATE SET active = excluded.active, status = excluded.status",
                )
                .bind(did)
                .bind(active)
                .bind(status)
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(())
}

async fn apply_record(
    conn: &mut PgConnection,
    seq: Seq,
    position: i64,
    e: &RecordEvent,
) -> Result<(), ProjectionError> {
    let uri = e.uri();
    let (cid, record) = match e.action {
        Action::Delete => {
            // A deletion can arrive after a newer version has replaced it.
            if matches!(e.collection.as_str(), Post::NSID | Page::NSID | WorldConfig::NSID) {
                sqlx::query("INSERT INTO version_deletions (uri, rev) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                    .bind(&uri)
                    .bind(&e.rev)
                    .execute(&mut *conn)
                    .await?;
            }
            (None, None)
        }
        Action::Create | Action::Update => {
            let malformed = |missing| ProjectionError::Malformed {
                seq,
                action: e.action,
                missing,
            };
            let cid = e.cid.as_deref().ok_or_else(|| malformed("a CID"))?;
            let record = e.record.as_ref().ok_or_else(|| malformed("a record"))?;
            sqlx::query(
                "INSERT INTO observed_versions AS v (uri, cid, rev, record, first_seq, first_rev) \
                 VALUES ($1, $2, $3, $4, $5, $3) \
                 ON CONFLICT (uri, cid) DO UPDATE SET rev = greatest(v.rev, excluded.rev), \
                     first_rev = least(v.first_rev, excluded.rev) \
                 WHERE excluded.rev NOT BETWEEN v.first_rev AND v.rev",
            )
            .bind(&uri)
            .bind(cid)
            .bind(&e.rev)
            .bind(record)
            .bind(position)
            .execute(&mut *conn)
            .await?;
            (Some(cid), Some(record))
        }
    };
    // Historical versions and deletions must never roll back the current pointer.
    sqlx::query(
        "INSERT INTO records AS r (uri, did, collection, rkey, rev, cid, record) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (uri) DO UPDATE SET rev = excluded.rev, cid = excluded.cid, record = excluded.record \
         WHERE r.rev < excluded.rev",
    )
    .bind(&uri)
    .bind(&e.did)
    .bind(&e.collection)
    .bind(&e.rkey)
    .bind(&e.rev)
    .bind(cid)
    .bind(record)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn apply_space_record(conn: &mut PgConnection, seq: Seq, e: &SpaceRecordEvent) -> Result<(), ProjectionError> {
    let (cid, record) = match e.action {
        Action::Delete => (None, None),
        Action::Create | Action::Update => {
            let malformed = |missing| ProjectionError::Malformed {
                seq,
                action: e.action,
                missing,
            };
            let cid = e.cid.as_deref().ok_or_else(|| malformed("a CID"))?;
            let record = e.record.as_ref().ok_or_else(|| malformed("a record"))?;
            (Some(cid), Some(record))
        }
    };
    // Replay old archive keys into the same row as new events, including tombstones.
    let legacy_space = from_legacy_space_uri(&e.space);
    let space = legacy_space.as_deref().unwrap_or(&e.space);
    sqlx::query(
        "INSERT INTO space_records AS r (space, did, collection, rkey, rev, cid, record) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (space, did, collection, rkey) DO UPDATE \
         SET rev = excluded.rev, cid = excluded.cid, record = excluded.record \
         WHERE r.rev < excluded.rev",
    )
    .bind(space)
    .bind(&e.did)
    .bind(&e.collection)
    .bind(&e.rkey)
    .bind(&e.rev)
    .bind(cid)
    .bind(record)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
