//! Durable, account-ordered writes to people’s PDSes and World tenors.
//!
//! Each claim has a generation as well as a lease owner. A worker that lost
//! its lease cannot publish a result, even if the same owner claims it again.
//! Admission retries use the original operation and strong reference.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use tokio::sync::watch;
use uuid::Uuid;

use crate::auth::{self, store::SessionRef};
use crate::writes::{client::Client, post};

pub mod cutoff;

const LEASE: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_secs(1);
pub(crate) const POST_KIND: &str = "create-post";

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Job {
    pub id: Uuid,
    pub account: String,
    pub op_id: String,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
    pub session_id: Option<Vec<u8>>,
}

/// Queues an operation once. Account insertion is serialized so a concurrent
/// insert cannot become visible ahead of an earlier uncommitted operation.
pub async fn enqueue(pool: &PgPool, account: &str, op_id: &str, kind: &str, payload: &Value) -> sqlx::Result<Uuid> {
    let mut tx = pool.begin().await?;
    let queued = insert(&mut tx, account, op_id, kind, payload, None, None)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(queued.id)
}

/// Look up a retry without inserting its body or depending on the scene host.
pub(crate) async fn existing_post<'e>(
    exec: impl sqlx::PgExecutor<'e>,
    account: &str,
    op_id: &str,
    request: &Value,
) -> sqlx::Result<Option<(Uuid, bool)>> {
    let row: Option<(Uuid, String, Option<Value>)> =
        sqlx::query_as("SELECT id, kind, request FROM service.outbox WHERE account = $1 AND op_id = $2")
            .bind(account)
            .bind(op_id)
            .fetch_optional(exec)
            .await?;
    Ok(row.map(|(id, kind, stored)| (id, kind == POST_KIND && stored.as_ref() == Some(request))))
}

pub(crate) struct Enqueued {
    pub id: Uuid,
    pub inserted: bool,
}

pub(crate) enum EnqueuePost {
    Ready(Enqueued),
    Conflict,
    Closed,
}

/// Commit with the author session locked by `Server::lock_write_session`.
pub(crate) async fn enqueue_public_post(
    mut tx: Transaction<'_, Postgres>,
    account: &str,
    op_id: &str,
    payload: &Value,
    request: &Value,
    session: &SessionRef,
    world: &str,
) -> sqlx::Result<EnqueuePost> {
    if !cutoff::lock_open(&mut tx, world).await? {
        let prior = existing_post(&mut *tx, account, op_id, request).await?;
        tx.commit().await?;
        return Ok(match prior {
            Some((id, true)) => EnqueuePost::Ready(Enqueued { id, inserted: false }),
            Some((_, false)) => EnqueuePost::Conflict,
            None => EnqueuePost::Closed,
        });
    }
    let queued = insert(
        &mut tx,
        account,
        op_id,
        POST_KIND,
        payload,
        Some(request),
        Some(session.as_bytes()),
    )
    .await?;
    tx.commit().await?;
    Ok(queued.map_or(EnqueuePost::Conflict, EnqueuePost::Ready))
}

async fn lock_account_order(tx: &mut Transaction<'_, Postgres>, account: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(account)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    account: &str,
    op_id: &str,
    kind: &str,
    payload: &Value,
    request: Option<&Value>,
    session: Option<&[u8]>,
) -> sqlx::Result<Option<Enqueued>> {
    lock_account_order(tx, account).await?;
    // A concurrent retry can win after the caller's initial lookup.
    let candidate = Uuid::now_v7();
    let stored = sqlx::query_scalar(
        "INSERT INTO service.outbox (id, account, op_id, kind, payload, request, session_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (account, op_id) DO UPDATE SET op_id = EXCLUDED.op_id \
         WHERE service.outbox.kind = EXCLUDED.kind \
           AND service.outbox.request IS NOT DISTINCT FROM EXCLUDED.request RETURNING id",
    )
    .bind(candidate)
    .bind(account)
    .bind(op_id)
    .bind(kind)
    .bind(payload)
    .bind(request)
    .bind(session)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(stored.map(|id| Enqueued {
        id,
        inserted: id == candidate,
    }))
}

/// Claims due jobs, preserving PDS write and tenor admission order per account.
///
/// A published post waiting on admission does not block later PDS writes.
/// Read-back-only posts and closed Worlds cannot block open jobs.
/// `attempts` is the claim generation, not a retry count alone.
pub async fn claim(pool: &PgPool, owner: &str, limit: i64, lease: Duration) -> sqlx::Result<Vec<Job>> {
    claim_matching(pool, owner, limit, lease, None, None).await
}

async fn claim_matching(
    pool: &PgPool,
    owner: &str,
    limit: i64,
    lease: Duration,
    kind: Option<&str>,
    id: Option<Uuid>,
) -> sqlx::Result<Vec<Job>> {
    sqlx::query_as(
        "UPDATE service.outbox o SET lease_owner = $1, lease_until = clock_timestamp() + $2, attempts = attempts + 1 \
         WHERE o.id IN ( \
             SELECT j.id FROM service.outbox j \
             LEFT JOIN service.public_post_cutoff g ON g.world = j.payload->>'world' AND j.kind = 'create-post' \
             WHERE j.state = 'queued' AND (NOT j.paused OR g.started IS NOT NULL OR g.pending_start IS NOT NULL) \
               AND j.next_attempt_at <= clock_timestamp() \
               AND (j.lease_until IS NULL OR j.lease_until <= clock_timestamp()) \
               AND ($4::text IS NULL OR j.kind = $4) AND ($5::uuid IS NULL OR j.id = $5) \
               AND (g.started IS NOT NULL OR g.pending_start IS NOT NULL OR (j.kind = 'create-post' AND j.payload->>'stage' = 'read_back') \
                 OR NOT EXISTS ( \
                   SELECT 1 FROM service.outbox e \
                   LEFT JOIN service.public_post_cutoff eg ON eg.world = e.payload->>'world' AND e.kind = 'create-post' \
                   WHERE e.account = j.account AND e.state = 'queued' AND e.sequence < j.sequence \
                     AND eg.started IS NULL AND eg.pending_start IS NULL \
                     AND (e.kind <> 'create-post' OR e.payload->>'stage' IS DISTINCT FROM 'read_back') \
                     AND NOT (j.kind = 'create-post' AND j.payload->>'stage' IN ('publish', 'publishing') \
                              AND e.kind = 'create-post' AND e.payload->>'stage' = 'admission'))) \
             ORDER BY (g.started IS NOT NULL OR g.pending_start IS NOT NULL OR (j.kind = 'create-post' AND j.payload->>'stage' = 'read_back')), \
                      j.sequence LIMIT $3 FOR UPDATE OF j SKIP LOCKED) \
         RETURNING o.id, o.account, o.op_id, o.kind, o.payload, o.attempts, o.session_id",
    )
    .bind(owner)
    .bind(lease)
    .bind(limit)
    .bind(kind)
    .bind(id)
    .fetch_all(pool)
    .await
}

pub(crate) async fn claim_post(pool: &PgPool, owner: &str, id: Option<Uuid>) -> sqlx::Result<Option<Job>> {
    Ok(claim_matching(pool, owner, 1, LEASE, Some(POST_KIND), id)
        .await?
        .into_iter()
        .next())
}

/// Records a final outcome only while this exact claim is still live.
pub async fn finish(pool: &PgPool, job: &Job, owner: &str, failed: bool, outcome: &Value) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE service.outbox SET state = $4, outcome = $5, lease_owner = NULL, lease_until = NULL, \
             payload = CASE WHEN kind = 'create-post' THEN payload - 'uploads' ELSE payload END \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp()",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(if failed { "failed" } else { "done" })
    .bind(outcome)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub(crate) enum DispatchPermission<T> {
    Open(T),
    Closed,
    Stale,
}

/// Record the PDS origin and uncertain stage before any external request. The
/// permission is checked again after this commit, at actual network dispatch.
pub(crate) async fn mark_publishing(
    pool: &PgPool,
    job: &Job,
    owner: &str,
    world: &str,
    pds: &str,
) -> sqlx::Result<DispatchPermission<()>> {
    let mut tx = pool.begin().await?;
    if !cutoff::lock_open(&mut tx, world).await? {
        return Ok(DispatchPermission::Closed);
    }
    let updated = sqlx::query(
        "UPDATE service.outbox SET payload = (payload - 'uploads') || jsonb_build_object('stage', 'publishing', 'pds', $5::text) \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp() AND payload->>'world' = $4 \
           AND payload->>'stage' IN ('publish', 'publishing') AND coalesce(payload->>'pds', $5) = $5",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(world)
    .bind(pds)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if updated.rows_affected() == 1 {
        DispatchPermission::Open(())
    } else {
        DispatchPermission::Stale
    })
}

/// Keep this transaction across the bounded external dispatch. It is not a
/// distributed acknowledgement: a disconnect can release the database locks
/// before the network request completes, and a timed-out PDS can still commit.
pub(crate) async fn dispatch_permission(
    pool: &PgPool,
    job: &Job,
    owner: &str,
    world: &str,
    stage: &str,
    generation: i64,
) -> sqlx::Result<DispatchPermission<Transaction<'static, Postgres>>> {
    let mut tx = pool.begin().await?;
    if !cutoff::lock_open(&mut tx, world).await? {
        return Ok(DispatchPermission::Closed);
    }
    // Evaluate the lease after obtaining the job lock: a wait for another
    // transaction must not let a previously checked lease expire unnoticed.
    let lease: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT lease_until FROM service.outbox \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' AND lease_until IS NOT NULL \
           AND payload->>'world' = $4 AND payload->>'stage' = $5 AND session_id = $6 FOR SHARE",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(world)
    .bind(stage)
    .bind(job.session_id.as_deref())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(lease) = lease else {
        return Ok(DispatchPermission::Stale);
    };
    // A switch can leave the session live but rotate its grant. Check the
    // generation that prepared this request after both lock waits.
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM service.oauth_sessions WHERE id = $1 AND NOT revoked \
           AND generation = $3 AND NOT refreshing AND expires_at > clock_timestamp() AND $2 > clock_timestamp())",
    )
    .bind(job.session_id.as_deref())
    .bind(lease)
    .bind(generation)
    .fetch_one(&mut *tx)
    .await?;
    Ok(if active {
        DispatchPermission::Open(tx)
    } else {
        DispatchPermission::Stale
    })
}

/// Makes a stage transition durable before the corresponding outbound call.
pub(crate) async fn advance(pool: &PgPool, job: &Job, owner: &str, payload: &Value) -> sqlx::Result<bool> {
    // A read-back-only post gave up its position. If the record appeared,
    // join behind any sends that could have started in the meantime.
    if job.payload.get("stage").and_then(Value::as_str) == Some("read_back") {
        let mut tx = pool.begin().await?;
        lock_account_order(&mut tx, &job.account).await?;
        let updated = sqlx::query(
            "UPDATE service.outbox SET payload = $4, sequence = DEFAULT \
             WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
               AND lease_until > clock_timestamp() AND payload->>'stage' = 'read_back'",
        )
        .bind(job.id)
        .bind(owner)
        .bind(job.attempts)
        .bind(payload)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(updated.rows_affected() == 1);
    }
    let updated = sqlx::query(
        "UPDATE service.outbox SET payload = $4 \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp()",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(payload)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// An admission must not overtake an earlier send still in the queue.
pub(crate) async fn may_submit(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM service.outbox j \
         WHERE j.id = $1 AND j.lease_owner = $2 AND j.attempts = $3 AND j.state = 'queued' \
           AND j.lease_until > clock_timestamp() AND j.payload->>'stage' = 'admission' \
           AND NOT EXISTS (SELECT 1 FROM service.outbox e \
               LEFT JOIN service.public_post_cutoff eg ON eg.world = e.payload->>'world' AND e.kind = 'create-post' \
               WHERE e.account = j.account AND e.state = 'queued' AND e.sequence < j.sequence AND eg.started IS NULL AND eg.pending_start IS NULL \
                 AND (e.kind <> 'create-post' OR e.payload->>'stage' IS DISTINCT FROM 'read_back')))",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .fetch_one(pool)
    .await
}

fn retry_delay(job: &Job) -> Duration {
    let exponent = u32::try_from(job.attempts.clamp(1, 6)).unwrap_or(6);
    Duration::from_secs(1_u64 << exponent)
}

/// Reschedules a PDS write only when the caller knows no request was sent.
pub(crate) async fn retry_publication(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE service.outbox SET next_attempt_at = clock_timestamp() + $4, lease_owner = NULL, lease_until = NULL \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp() AND payload->>'stage' = 'publish'",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(retry_delay(job))
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Only an exact read at the original PDS can settle this attempt. Do not
/// send another create or edit, even if the cast later permits it again.
pub(crate) async fn read_back_only(pool: &PgPool, job: &Job, owner: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE service.outbox SET payload = payload || jsonb_build_object('stage', 'read_back'), \
         outcome = jsonb_build_object('error', 'publication_uncertain'), \
         next_attempt_at = clock_timestamp() + $4, lease_owner = NULL, lease_until = NULL \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp() AND payload->>'stage' IN ('publishing', 'read_back')",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(retry_delay(job))
    .execute(pool)
    .await?;
    Ok(())
}

/// Releases the lease and delays the next try. A pending admission still
/// blocks later admissions, but not later PDS writes.
pub(crate) async fn reschedule(pool: &PgPool, job: &Job, owner: &str, outcome: &Value) -> sqlx::Result<bool> {
    let delay = retry_delay(job);
    let updated = sqlx::query(
        "UPDATE service.outbox SET outcome = $4, next_attempt_at = clock_timestamp() + $5, \
         lease_owner = NULL, lease_until = NULL \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp()",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(outcome)
    .bind(delay)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Counts only fenced admission failures, not publication claims or ordering waits.
/// Exhaustion releases account ordering so subsequent admissions can proceed.
pub(crate) async fn retry_admission(
    pool: &PgPool,
    job: &Job,
    owner: &str,
    pending: &Value,
    reason: &str,
) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE service.outbox SET admission_failures = admission_failures + 1, \
         state = CASE WHEN admission_failures + 1 >= 6 THEN 'failed' ELSE 'queued' END, \
         outcome = CASE WHEN admission_failures + 1 >= 6 \
             THEN jsonb_build_object('error', $5::text) ELSE $4 END, \
         next_attempt_at = clock_timestamp() + make_interval(secs => (1 << least(admission_failures + 1, 5))::double precision), \
         lease_owner = NULL, lease_until = NULL \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp() AND payload->>'stage' = 'admission'",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(pending)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Pauses admission until the same author signs in again. If a new session
/// already replaced this claim's reference, release it for an immediate retry.
pub(crate) async fn pause(pool: &PgPool, job: &Job, owner: &str, outcome: &Value) -> sqlx::Result<bool> {
    let updated = sqlx::query(
        "UPDATE service.outbox SET outcome = $4, paused = session_id IS NOT DISTINCT FROM $5, \
         next_attempt_at = clock_timestamp(), lease_owner = NULL, lease_until = NULL \
         WHERE id = $1 AND lease_owner = $2 AND attempts = $3 AND state = 'queued' \
           AND lease_until > clock_timestamp()",
    )
    .bind(job.id)
    .bind(owner)
    .bind(job.attempts)
    .bind(outcome)
    .bind(job.session_id.as_deref())
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

/// Binds unfinished work to a newly authenticated session for the same DID.
///
/// The caller must verify the session and DID before invoking this function.
/// A worker already in flight keeps its lease and is fenced on completion by
/// the new session. If the session itself was renewed, take the lease instead,
/// or a late failure of the old grant would pause the resumed job.
pub async fn resume_account<'e>(exec: impl sqlx::PgExecutor<'e>, did: &str, session: &SessionRef) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE service.outbox SET session_id = $2, \
         lease_owner = CASE WHEN session_id IS DISTINCT FROM $2 THEN lease_owner END, \
         lease_until = CASE WHEN session_id IS DISTINCT FROM $2 THEN lease_until END, \
         next_attempt_at = CASE WHEN paused THEN clock_timestamp() ELSE next_attempt_at END, paused = false \
         WHERE account = $1 AND kind = $3 AND state = 'queued'",
    )
    .bind(did)
    .bind(session.as_bytes())
    .bind(POST_KIND)
    .execute(exec)
    .await?;
    Ok(())
}

/// Runs until shutdown, finishing the current attempt before returning.
///
/// Expired leases are taken over after a restart; idle and failed database
/// polls wait rather than spinning. Start one worker per AppView instance.
pub async fn run(pool: PgPool, auth: Arc<auth::Server>, client: Arc<Client>, mut shutdown: watch::Receiver<bool>) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        let owner = Uuid::now_v7().to_string();
        match claim_post(&pool, &owner, None).await {
            Ok(Some(job)) => {
                if let Err(error) = post::process(&pool, &auth, &client, &job, &owner).await {
                    tracing::error!(%error, job = %job.id, "post outbox attempt failed");
                }
            }
            Ok(None) => {
                tokio::select! {
                    () = tokio::time::sleep(POLL) => {},
                    changed = shutdown.changed() => if changed.is_err() || *shutdown.borrow() { return; },
                }
            }
            Err(error) => {
                tracing::error!(%error, "claiming post outbox work failed");
                tokio::select! {
                    () = tokio::time::sleep(POLL) => {},
                    changed = shutdown.changed() => if changed.is_err() || *shutdown.borrow() { return; },
                }
            }
        }
    }
}
