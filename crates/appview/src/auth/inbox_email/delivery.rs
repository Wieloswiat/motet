//! Daily reminders are best effort. A missed reminder is safer than a duplicate
//! after the relay accepted a message but the worker lost the response.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use tokio::sync::watch;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use super::{Contact, Mailer};
use crate::auth::store::{SessionStore, StoreError};
use crate::auth::{Server, valid_player_did};
use crate::inbox::{DailyWindow, daily_window};

pub(in crate::auth) async fn run(server: Arc<Server>, mut shutdown: watch::Receiver<bool>) {
    tokio::select! {
        biased;
        _ = shutdown.wait_for(|stopping| *stopping) => {},
        () = poll(&server) => {},
    }
}

async fn poll(server: &Server) {
    let mut checks = interval(Duration::from_secs(5));
    let mut cleanup = interval(Duration::from_secs(60));
    checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    cleanup.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = checks.tick() => if let Some(mail) = &server.mail
                && one(server, mail.as_ref()).await.is_err()
            {
                tracing::warn!("Inbox email check failed");
            },
            _ = cleanup.tick() => if expire(&server.pool).await.is_err() {
                tracing::warn!("Inbox email cleanup failed");
            },
        }
    }
}

async fn transaction(pool: &PgPool) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

#[derive(sqlx::FromRow)]
struct Reservation {
    actor: String,
    revision: Uuid,
    after_seq: i64,
    next_check: DateTime<Utc>,
}

// Commit the delay before ranking posts. A timeout or crash must not pin a
// slow account at the front of the queue, or prevent a player from opting out.
async fn reserve(pool: &PgPool) -> Result<Option<Reservation>, sqlx::Error> {
    let mut tx = transaction(pool).await?;
    let check = sqlx::query_as(
        "UPDATE service.inbox_email SET next_check = clock_timestamp() + interval '15 minutes' \
         WHERE revision = (SELECT revision FROM service.inbox_email \
             WHERE verified AND next_check <= statement_timestamp() \
             ORDER BY next_check LIMIT 1 FOR UPDATE SKIP LOCKED) \
         RETURNING actor, revision, after_seq, next_check",
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(check)
}

async fn one(server: &Server, mail: &dyn Mailer) -> Result<(), StoreError> {
    if let Some(check) = reserve(&server.pool).await? {
        dispatch(server, mail, &check).await?;
    }
    Ok(())
}

async fn dispatch(server: &Server, mail: &dyn Mailer, check: &Reservation) -> Result<(), StoreError> {
    let mut tx = transaction(&server.pool).await?;
    let contact = claim(&mut tx, &server.store, check).await?;
    // The commit authorizes one attempt, not a job to retry. Release all
    // database locks before SMTP, even if shutdown cancels the exchange.
    tx.commit().await?;
    if let Some(contact) = contact
        && mail.remind(&contact.address).await.is_err()
    {
        tracing::warn!("Inbox reminder delivery unconfirmed");
    }
    Ok(())
}

async fn claim(
    conn: &mut PgConnection,
    store: &SessionStore,
    check: &Reservation,
) -> Result<Option<Contact>, StoreError> {
    let Some(window) = daily_window(conn, &check.actor, check.after_seq, None).await? else {
        return Ok(None);
    };
    // A conversion must not commit between the final cutoff check and the
    // send decision. Do not hold this lock while ranking or contacting SMTP.
    if window.unread_id.is_some() {
        crate::api::lock_public_reads(conn).await?;
    }
    consume(conn, store, check, &window, None).await
}

async fn consume(
    conn: &mut PgConnection,
    store: &SessionStore,
    check: &Reservation,
    window: &DailyWindow,
    now: Option<DateTime<Utc>>,
) -> Result<Option<Contact>, StoreError> {
    if window.frontier <= check.after_seq {
        return Ok(None);
    }

    // Recheck local time and account activity in the claim's snapshot. Before
    // sending, reject a stale projection or changed reader choices.
    // Never wait behind a concurrent cancellation using an old clock reading.
    let sealed = sqlx::query_scalar::<_, Option<Vec<u8>>>(concat!(
        "WITH reserved AS MATERIALIZED (
            SELECT revision FROM service.inbox_email
            WHERE actor = $1 AND revision = $5 AND verified AND after_seq = $2 AND next_check = $6
            FOR UPDATE SKIP LOCKED
        )",
        include_str!("../../inbox/daily.sql"),
        "UPDATE service.inbox_email e SET after_seq = CASE WHEN s.active THEN $7 ELSE s.archive_seq END,
             next_check = CASE WHEN s.active AND $9::text IS NOT NULL
                               THEN clock_timestamp() + interval '24 hours' ELSE e.next_check END
         FROM reserved r CROSS JOIN ready s
         WHERE e.revision = r.revision AND e.next_check > clock_timestamp() AND s.archive_seq >= $7
           AND (NOT s.active OR $9 IS NULL OR (
               s.archive_seq = $7 AND s.settings = $8 AND $10::text IS NOT NULL
               AND $11::text IS NOT NULL
               AND NOT EXISTS (SELECT FROM service.moderation_safety WHERE actor IN ($10, $11) AND $1 = ANY(blocked))
               AND NOT EXISTS (SELECT FROM service.inbox_reads WHERE actor = $1 AND id = $9)
               AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $10 AND reads_restricted)
           ))
         RETURNING CASE WHEN s.active AND $9 IS NOT NULL THEN e.sealed END"
    ))
    .bind(&check.actor)
    .bind(check.after_seq)
    .bind(crate::projection::PROJECTION_VERSION)
    .bind(now)
    .bind(check.revision)
    .bind(check.next_check)
    .bind(window.frontier)
    .bind(&window.settings)
    .bind(&window.unread_id)
    .bind(&window.world)
    .bind(&window.author)
    .fetch_optional(conn)
    .await?;
    let Some(sealed) = sealed.flatten() else {
        return Ok(None);
    };
    let contact = store.open_contact(check.revision, sealed)?;
    if contact.actor != check.actor || contact.code.is_some() || !valid_player_did(&contact.actor) {
        return Err(StoreError::Unseal);
    }
    Ok(Some(contact))
}

async fn expire(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = transaction(pool).await?;
    sqlx::query(
        "DELETE FROM service.inbox_email WHERE revision IN ( \
             SELECT revision FROM service.inbox_email WHERE NOT verified AND expires_at <= statement_timestamp() \
             ORDER BY expires_at LIMIT 32 FOR UPDATE SKIP LOCKED)",
    )
    .execute(&mut *tx)
    .await?;
    // Several requests can share a bucket. Delete only the expired attempts.
    sqlx::query(
        "DELETE FROM service.inbox_email_limits WHERE ctid IN ( \
             SELECT ctid FROM service.inbox_email_limits \
             WHERE requested_at <= statement_timestamp() - interval '1 hour' \
             ORDER BY requested_at LIMIT 120 FOR UPDATE SKIP LOCKED)",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

#[cfg(test)]
mod tests;
