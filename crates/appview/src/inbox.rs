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
use sqlx::types::Json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use crate::api::{State, invalid, limit, optional_param, scene_response, validate_params};
use crate::auth;
use crate::world_details::with_worlds;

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
async fn transaction(pool: &PgPool) -> Result<Transaction<'_, Postgres>, XrpcError> {
    let mut tx = pool.begin().await.map_err(|e| database_error(&e))?;
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    Ok(tx)
}

macro_rules! with_feed {
    ($query:literal) => {
        with_worlds!(concat!(
            include_str!("inbox/visible.sql"),
            include_str!("inbox/feed.sql"),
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
        r#"SELECT s.archive_seq AS frontier, s.settings, candidate.id AS unread_id, candidate.world
           FROM ready s LEFT JOIN LATERAL (
               SELECT e.id, e.world FROM events e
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
    if !matches!(filter, "all" | "needs" | "player" | "watching" | "unread") {
        return Err(invalid("filter"));
    }
    let cursor = optional_param(&input, "cursor");
    if cursor.is_some_and(|id| !valid_id(id)) {
        return Err(invalid("cursor"));
    }
    let limit = i64::try_from(limit(&input)?).map_err(|_| XrpcError::Internal)?;
    let mut tx = transaction(&state.pool).await?;
    let Json(page) = sqlx::query_scalar::<_, Json<InboxOutput>>(with_feed!("inbox/page.sql"))
        .bind(actor)
        .bind(filter)
        .bind(cursor)
        .bind(limit)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    tx.commit().await.map_err(|e| database_error(&e))?;
    Ok(scene_response(page))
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
    let mut tx = transaction(&state.pool).await?;
    let found: bool = sqlx::query_scalar(READ_SQL)
        .bind(actor)
        .bind(request.id)
        .bind(request.read)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| database_error(&e))?;
    tx.commit().await.map_err(|e| database_error(&e))?;
    if !found && !all {
        return Err(XrpcError::NotFound);
    }
    Ok(scene_response(Saved { actor, ok: true }))
}

#[cfg(test)]
pub(crate) mod daily_tests;
