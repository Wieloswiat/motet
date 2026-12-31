//! A private view of current public activity. An admission and a follow
//! are neither membership credentials nor permission to read a Space.

use std::sync::Arc;

use axum::response::Response;
use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_inbox::{self as feed, InboxOutput};
use motet_lexicons::at_motet_pilot_inboxread::{self as mark, InboxReadInput};
use motet_lexicons::{at_motet_pilot_inboxsettings, at_motet_pilot_inboxupdate};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Serialize;
use sqlx::postgres::PgArguments;
use sqlx::query::QueryAs;
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::api::{State, invalid, limit, optional_param, scene_response, validate_params};
use crate::auth::{self, store::SessionRef};
use crate::world_details::with_public_posts;

mod settings;

const INBOX: Method = Method {
    nsid: feed::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const SETTINGS: Method = Method {
    nsid: at_motet_pilot_inboxsettings::NSID,
    ..INBOX
};
const READ: Method = Method {
    nsid: mark::NSID,
    kind: Kind::Procedure,
    max_body: 4096,
    ..INBOX
};
const UPDATE: Method = Method {
    nsid: at_motet_pilot_inboxupdate::NSID,
    ..READ
};

pub(crate) fn is_method(nsid: &str) -> bool {
    [INBOX, SETTINGS, READ, UPDATE].iter().any(|method| method.nsid == nsid)
}

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service
        .method(INBOX, inbox)
        .method(READ, read)
        .method(SETTINGS, settings::get)
        .method(UPDATE, settings::update)
}

// The active browser session chooses the reader. A stale page cannot select
// a different account by header, input DID or cursor.
fn account<'a>(caller: &'a Caller, input: &Input) -> Result<&'a str, XrpcError> {
    if let Caller::AppviewSession { did, .. } = caller
        && auth::matches_account(&input.headers, did, true)
    {
        return Ok(did);
    }
    Err(XrpcError::AuthRequired)
}

#[derive(Serialize)]
struct Saved<'a> {
    actor: &'a str,
    ok: bool,
}

fn database_error(error: &sqlx::Error) -> XrpcError {
    // Constraint diagnostics can contain the reader's settings.
    let code = error.as_database_error().and_then(sqlx::error::DatabaseError::code);
    tracing::error!(?code, "inbox database operation");
    XrpcError::Internal
}

// Even a short page can require ranking old admissions in a busy World.
// Bound that work in PostgreSQL, including after an HTTP disconnect.
async fn transaction(pool: &PgPool) -> Result<Transaction<'static, Postgres>, XrpcError> {
    let mut tx = pool.begin().await.map_err(|e| database_error(&e))?;
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    Ok(tx)
}

// Let sign-out overtake a wait for conversion, even if the conversion rolls
// back. Hold the cutoff from before a subscription lookup through commit.
async fn lock_visibility(
    state: &State,
    caller: &Caller,
    input: &Input,
) -> Result<(SessionRef, Transaction<'static, Postgres>), XrpcError> {
    let (_, session) = state.auth.delegated_session(caller, &input.headers).await?;
    let mut tx = transaction(&state.pool).await?;
    crate::api::lock_public_reads(&mut tx).await.map_err(|_| changed())?;
    Ok((session, tx))
}

async fn lock(
    state: &State,
    caller: &Caller,
    input: &Input,
) -> Result<(SessionRef, Transaction<'static, Postgres>), XrpcError> {
    let (session, mut tx) = lock_visibility(state, caller, input).await?;
    state
        .auth
        .lock_write_session_in(&mut tx, caller, &input.headers, session)
        .await?;
    Ok((session, tx))
}

fn changed() -> XrpcError {
    XrpcError::Protocol {
        status: axum::http::StatusCode::CONFLICT,
        name: "InboxChanged",
        message: "Your Inbox changed. Refresh to see the latest posts.".into(),
    }
}

// Recheck all Worlds and authors behind the counts and cursor (up to 500
// events). A block by a writer won't change the reader's settings stamp.
// Return the latest position to distinguish unrelated ingestion from sign-out.
async fn check(
    conn: &mut PgConnection,
    actor: &str,
    session: SessionRef,
    worlds: &[String],
    ranked: Option<(&[u8], &[String])>,
) -> Result<i64, XrpcError> {
    let (stamp, authors) = ranked.unzip();
    let (unchanged, frontier): (bool, i64) = sqlx::query_as(concat!(
        "WITH live AS (SELECT FROM service.oauth_sessions WHERE id = $2 AND NOT revoked \
                       AND expires_at > clock_timestamp())",
        include_str!("inbox/checkpoint.sql"),
        "SELECT ($4::bytea IS NULL OR stamp = $4) \
             AND NOT EXISTS (SELECT FROM service.moderation_safety \
                             WHERE (actor = ANY($3) OR actor = ANY($5)) AND $1 = ANY(blocked)) \
             AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = ANY($3) AND reads_restricted), frontier \
         FROM live CROSS JOIN checkpoint \
         WHERE NOT EXISTS (SELECT FROM projection.accounts WHERE did = $1 AND NOT active)"
    ))
    .bind(actor)
    .bind(session.as_bytes())
    .bind(worlds)
    .bind(stamp)
    .bind(authors)
    .fetch_optional(conn)
    .await
    .map_err(|e| database_error(&e))?
    .ok_or(XrpcError::AuthRequired)?;
    if !unchanged {
        return Err(changed());
    }
    Ok(frontier)
}

// New batches often affect unrelated Worlds. In that case, read the current
// page once more instead of invalidating it. Never replay a mutation.
type Snapshot<T> = (T, Vec<String>, Vec<String>, Vec<u8>, i64);

async fn page<'q, T: Serialize + serde::de::DeserializeOwned + Send + Unpin + 'static>(
    state: &State,
    caller: &Caller,
    input: &Input,
    query: impl Fn() -> QueryAs<'q, Postgres, Snapshot<Json<T>>, PgArguments>,
) -> Result<Response, XrpcError> {
    let actor = account(caller, input)?;
    for _ in 0..2 {
        let mut tx = transaction(&state.pool).await?;
        let (Json(value), worlds, authors, stamp, frontier) =
            query().fetch_one(&mut *tx).await.map_err(|e| database_error(&e))?;
        tx.commit().await.map_err(|e| database_error(&e))?;
        let (session, mut tx) = lock(state, caller, input).await?;
        let latest = check(&mut tx, actor, session, &worlds, Some((&stamp, &authors))).await?;
        tx.commit().await.map_err(|e| database_error(&e))?;
        if latest == frontier {
            return Ok(scene_response(value));
        }
    }
    Err(changed())
}

macro_rules! with_feed {
    ($query:literal) => {
        with_public_posts!(concat!(
            include_str!("inbox/visible.sql"),
            ", readable_versions AS NOT MATERIALIZED ( \
                 SELECT v.uri, v.cid, v.record FROM projection.record_versions v WHERE true",
            include_str!("post_history/public_links.sql"),
            ") ",
            include_str!("inbox/feed.sql"),
            include_str!("inbox/checkpoint.sql"),
            include_str!($query)
        ))
    };
}

const READ_SQL: &str = with_feed!("inbox/read.sql");

#[derive(sqlx::FromRow)]
pub(crate) struct DailyWindow {
    pub(crate) frontier: i64,
    pub(crate) settings: Vec<u8>,
    pub(crate) unread_id: Option<String>,
    pub(crate) world: Option<String>,
    pub(crate) author: Option<String>,
}

/// During quiet hours or without a reliable position, leave the baseline alone.
/// A known inactive reader consumes the window without a reminder.
pub(crate) async fn daily_window(
    conn: &mut PgConnection,
    actor: &str,
    after_seq: i64,
    now: Option<DateTime<Utc>>,
) -> Result<Option<DailyWindow>, sqlx::Error> {
    // Filter only after ranking the Inbox's 500 events. A redelivery can change
    // the revision of an admission but not when we first observed that exact pin.
    sqlx::query_as(concat!(
        with_feed!("inbox/daily.sql"),
        r#"SELECT s.archive_seq AS frontier, s.settings, candidate.id AS unread_id, candidate.world, candidate.author
           FROM ready s LEFT JOIN LATERAL (
               SELECT e.id, e.world, e.author FROM events e
               JOIN projection.observed_versions v ON v.uri = e.admission_uri AND v.cid = e.admission_cid
               WHERE s.active AND s.archive_seq > $2 AND v.first_seq > $2 AND v.first_seq <= s.archive_seq
                 AND NOT EXISTS (SELECT FROM service.inbox_reads r WHERE r.actor = $1 AND r.id = e.id)
               ORDER BY e.rev DESC, e.admission_uri COLLATE "C" DESC LIMIT 1
           ) candidate ON true"#
    ))
    .bind(actor)
    .bind(after_seq)
    .bind(crate::projection::PROJECTION_VERSION)
    .bind(now)
    .fetch_optional(conn)
    .await
}

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

async fn inbox(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let actor = account(&caller, &input)?;
    validate_params(&input, &["filter", "limit", "cursor"])?;
    let filter = optional_param(&input, "filter").unwrap_or("all");
    if !matches!(
        filter,
        "all" | "needs" | "needsUnread" | "player" | "watching" | "unread"
    ) {
        return Err(invalid("filter"));
    }
    let cursor = optional_param(&input, "cursor");
    if cursor.is_some_and(|id| !valid_id(id)) {
        return Err(invalid("cursor"));
    }
    let limit = i64::try_from(limit(&input)?).map_err(|_| XrpcError::Internal)?;
    page::<InboxOutput>(&state, &caller, &input, || {
        sqlx::query_as(with_feed!("inbox/page.sql"))
            .bind(actor)
            .bind(filter)
            .bind(cursor)
            .bind(limit)
    })
    .await
}

async fn read(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let actor = account(&caller, &input)?;
    validate_params(&input, &[])?;
    let request: InboxReadInput = serde_json::from_slice(&input.body).map_err(|_| invalid("read request"))?;
    if request.actor != actor {
        return Err(XrpcError::AuthRequired);
    }
    let all = request.all.unwrap_or(false);
    if !request.extra.is_empty()
        || all == request.id.is_some()
        || (all && !request.read)
        || request.id.as_deref().is_some_and(|id| !valid_id(id))
    {
        return Err(invalid("read request"));
    }
    // Ranking can be slow. The marks are tentative until we lock the original session.
    let (session, mut tx) = lock_visibility(&state, &caller, &input).await?;
    let (found, worlds, authors, stamp, frontier): Snapshot<bool> = sqlx::query_as(READ_SQL)
        .bind(actor)
        .bind(request.id)
        .bind(request.read)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    state
        .auth
        .lock_write_session_in(&mut tx, &caller, &input.headers, session)
        .await?;
    if check(&mut tx, actor, session, &worlds, Some((&stamp, &authors))).await? != frontier {
        return Err(changed());
    }
    tx.commit().await.map_err(|e| database_error(&e))?;
    if !found && !all {
        return Err(XrpcError::NotFound);
    }
    Ok(scene_response(Saved { actor, ok: true }))
}

#[cfg(test)]
pub(crate) mod daily_tests;
