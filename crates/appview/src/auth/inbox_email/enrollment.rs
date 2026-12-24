//! The caller holds the session and actor locks and commits refusals that consume a guess.

use axum::http::StatusCode;
use sqlx::PgConnection;
use subtle::ConstantTimeEq as _;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Command, Contact, Outcome};
use crate::auth::{Server, store::SessionStore};

const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

pub(super) async fn apply(
    server: &Server,
    conn: &mut PgConnection,
    actor: &str,
    command: Command,
) -> Result<Outcome, StatusCode> {
    let enabled = server.mail.is_some();
    let store = &server.store;
    if !enabled && matches!(command, Command::Request { .. } | Command::Verify { .. }) {
        return Err(UNAVAILABLE);
    }
    let mut current: Option<(Uuid, Vec<u8>, bool, bool)> = sqlx::query_as(
        "SELECT revision, sealed, verified, NOT verified AND (expires_at <= clock_timestamp() OR failures >= 5) \
         FROM service.inbox_email WHERE actor = $1 FOR UPDATE",
    )
    .bind(actor)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|_| UNAVAILABLE)?;
    if let Some((revision, _, _, true)) = current {
        remove(conn, actor, revision).await?;
        current = None;
    }
    let off = Outcome {
        state: if enabled { "off" } else { "unavailable" },
        revision: None,
        hint: None,
        verification: None,
    };
    let Some((revision, sealed, verified, _)) = current else {
        return match command {
            Command::Status {} => Ok(off),
            Command::Request { address } => request(store, conn, actor, address).await,
            Command::Verify { .. } | Command::Remove { .. } => Err(StatusCode::CONFLICT),
        };
    };
    let contact = store.open_contact(revision, sealed).ok();
    if contact.as_ref().is_some_and(|contact| contact.actor != actor) {
        return Err(UNAVAILABLE);
    }
    // Opt-out must still work when a sealing key is unavailable.
    if let Command::Remove { revision: expected } = command {
        if expected != revision {
            return Err(StatusCode::CONFLICT);
        }
        remove(conn, actor, revision).await?;
        return Ok(off);
    }
    let Some(contact) = contact.filter(|c| c.code.is_none() == verified && valid_address(&c.address)) else {
        // A database flag alone cannot establish consent or authorize a hint.
        return match command {
            Command::Status {} => Ok(Outcome {
                state: "reset",
                revision: Some(revision),
                ..off
            }),
            _ => Err(UNAVAILABLE),
        };
    };
    match command {
        Command::Status {} => Ok(active(revision, &contact)),
        Command::Verify {
            revision: expected,
            code,
        } if expected == revision && !verified => verify(store, conn, revision, contact, &Zeroizing::new(code)).await,
        _ => Err(StatusCode::CONFLICT),
    }
}

fn active(revision: Uuid, contact: &Contact) -> Outcome {
    let (local, domain) = contact.address.split_once('@').expect("validated mailbox");
    let initial = |part: &str| part.chars().next().filter(|_| part.len() > 1).unwrap_or('*');
    Outcome {
        state: if contact.code.is_some() { "pending" } else { "daily" },
        revision: Some(revision),
        hint: Some(format!("{}***@{}***", initial(local), initial(domain))),
        verification: None,
    }
}

async fn remove(conn: &mut PgConnection, actor: &str, revision: Uuid) -> Result<(), StatusCode> {
    sqlx::query("DELETE FROM service.inbox_email WHERE actor = $1 AND revision = $2")
        .bind(actor)
        .bind(revision)
        .execute(conn)
        .await
        .map_err(|_| UNAVAILABLE)?;
    Ok(())
}

async fn request(
    store: &SessionStore,
    conn: &mut PgConnection,
    actor: &str,
    address: String,
) -> Result<Outcome, StatusCode> {
    if !valid_address(&address) {
        return Err(StatusCode::BAD_REQUEST);
    }
    reserve(store, conn, actor, &address).await?;
    let contact = Contact {
        actor: actor.to_owned(),
        address,
        code: Some(new_code()?),
    };
    let revision = Uuid::now_v7();
    let sealed = store.seal_contact(revision, &contact).map_err(|_| UNAVAILABLE)?;
    sqlx::query(
        "INSERT INTO service.inbox_email (actor, revision, sealed, verified, expires_at) \
         VALUES ($1, $2, $3, false, clock_timestamp() + interval '15 minutes')",
    )
    .bind(actor)
    .bind(revision)
    .bind(sealed)
    .execute(conn)
    .await
    .map_err(|_| UNAVAILABLE)?;
    let mut outcome = active(revision, &contact);
    outcome.verification = Some(contact);
    Ok(outcome)
}

fn valid_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    address.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
        })
        && domain
            .rsplit_once('.')
            .is_some_and(|(_, tld)| tld.bytes().any(|b| b.is_ascii_alphabetic()))
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

async fn reserve(store: &SessionStore, conn: &mut PgConnection, actor: &str, address: &str) -> Result<(), StatusCode> {
    // Every request shares the global limit. Serialize admission across replicas
    // before counting, even when none of the buckets exist yet.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('service.inbox_email_limits', 0))")
        .execute(&mut *conn)
        .await
        .map_err(|_| UNAVAILABLE)?;
    sqlx::query(
        "DELETE FROM service.inbox_email_limits WHERE requested_at <= statement_timestamp() - interval '1 hour'",
    )
    .execute(&mut *conn)
    .await
    .map_err(|_| UNAVAILABLE)?;
    // Record only accepted requests: 40 per hour means at most 120 live rows,
    // regardless of how many addresses are submitted or removed.
    let reserved = sqlx::query(
        "WITH quotas(bucket, cap) AS (VALUES ($1::bytea, 3), ($2::bytea, 3), ($3::bytea, 40)) \
         INSERT INTO service.inbox_email_limits (bucket, requested_at) \
         SELECT bucket, statement_timestamp() FROM quotas \
         WHERE NOT EXISTS (SELECT FROM quotas q JOIN service.inbox_email_limits l USING (bucket) \
                           GROUP BY q.bucket, q.cap HAVING count(*) >= q.cap)",
    )
    .bind(store.contact_bucket("actor", &actor.to_ascii_lowercase()))
    .bind(store.contact_bucket("address", &Zeroizing::new(address.to_ascii_lowercase())))
    .bind(store.contact_bucket("global", ""))
    .execute(conn)
    .await
    .map_err(|_| UNAVAILABLE)?;
    if reserved.rows_affected() == 0 {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    Ok(())
}

fn new_code() -> Result<String, StatusCode> {
    const SPACE: u32 = 100_000_000;
    // Reject the incomplete range so all eight-digit strings are equally likely.
    loop {
        let n = getrandom::u32().map_err(|_| UNAVAILABLE)?;
        if n < u32::MAX - u32::MAX % SPACE {
            return Ok(format!("{:08}", n % SPACE));
        }
    }
}

async fn verify(
    store: &SessionStore,
    conn: &mut PgConnection,
    revision: Uuid,
    mut contact: Contact,
    code: &str,
) -> Result<Outcome, StatusCode> {
    let expected = Zeroizing::new(contact.code.take().ok_or(StatusCode::CONFLICT)?);
    // Count malformed guesses too. Only the exact eight ASCII digits can match.
    if !bool::from(expected.as_bytes().ct_eq(code.as_bytes())) {
        let failures: i32 = sqlx::query_scalar(
            "UPDATE service.inbox_email SET failures = failures + 1 WHERE revision = $1 RETURNING failures",
        )
        .bind(revision)
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| UNAVAILABLE)?;
        if failures >= 5 {
            remove(conn, &contact.actor, revision).await?;
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        return Err(StatusCode::BAD_REQUEST);
    }
    let next = Uuid::now_v7();
    let sealed = store.seal_contact(next, &contact).map_err(|_| UNAVAILABLE)?;
    // Start at confirmation. Only an initialized, empty projection precedes batch zero.
    let updated = sqlx::query(
        "UPDATE service.inbox_email SET revision = $2, sealed = $3, verified = true, \
         expires_at = NULL, failures = 0, after_seq = COALESCE(m.archive_seq, -1), \
         next_check = clock_timestamp() + interval '24 hours' FROM projection.meta m \
         WHERE revision = $1 AND expires_at > clock_timestamp() \
           AND m.version = $4 AND (m.archive_seq IS NULL OR m.archive_seq >= 0)",
    )
    .bind(revision)
    .bind(next)
    .bind(sealed)
    .bind(crate::projection::PROJECTION_VERSION)
    .execute(conn)
    .await
    .map_err(|_| UNAVAILABLE)?;
    if updated.rows_affected() != 1 {
        return Err(StatusCode::CONFLICT);
    }
    Ok(active(next, &contact))
}

#[cfg(test)]
mod tests;
