use atproto_dasl::Cid;
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_moderation::{ModerationInput, ModerationOutput, Report};
use motet_lexicons::{Record as _, at_motet_pilot_post::Post};
use motet_xrpc::XrpcError;
use motet_xrpc::server::Input;
use sqlx::PgConnection;
use unicode_segmentation::UnicodeSegmentation as _;
use uuid::Uuid;

use super::{Moderators, conflict, forbidden, invalid};
use crate::{api, auth};

const PAGE: usize = 25;

pub(super) fn parse(moderators: &Moderators, actor: &str, input: &Input) -> Result<(ModerationInput, bool), XrpcError> {
    let request: ModerationInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if request.actor != actor {
        return Err(forbidden());
    }
    let moderator = moderators.0.contains(&request.actor);
    validate(&request)?;
    if !moderator && !matches!(request.action.as_str(), "history" | "report") {
        return Err(forbidden());
    }
    Ok((request, moderator))
}

pub(super) async fn handle(
    conn: &mut PgConnection,
    moderators: &Moderators,
    actor: &str,
    input: &Input,
) -> Result<Response, XrpcError> {
    let (request, moderator) = parse(moderators, actor, input)?;
    let available = moderators.0.iter().any(|did| did != actor);
    let mut rows = match request.action.as_str() {
        "report" => vec![submit(conn, moderators, &request).await?],
        "history" | "list" => page(conn, &request).await?,
        "read" | "dismiss" | "resolve" => vec![review(conn, &request).await?],
        _ => return Err(invalid()),
    };
    let cursor = if rows.len() > PAGE {
        rows.truncate(PAGE);
        rows.last().map(|row| row.id.to_string())
    } else {
        None
    };
    api::lock_public_reads(conn).await.map_err(|_| XrpcError::Internal)?;
    hide_restricted_pins(conn, &mut rows).await?;
    Ok(api::scene_response(ModerationOutput {
        op: request.op,
        moderator,
        available,
        reports: rows.into_iter().map(Report::from).collect(),
        cursor,
        extra: serde_json::Map::new(),
    }))
}

// Check after deciding an exact retry. The case and the reporter's private
// note survive a cutoff, but the case must not keep a link to hidden play.
async fn hide_restricted_pins(conn: &mut PgConnection, rows: &mut [Row]) -> Result<(), XrpcError> {
    let ids: Vec<_> = rows.iter().filter(|row| row.uri.is_some()).map(|row| row.id).collect();
    if ids.is_empty() {
        return Ok(());
    }
    // Use observed versions: replacing or deleting the author's record does
    // not change which World the reported version belonged to.
    let public: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT r.id FROM service.platform_reports r \
         JOIN projection.observed_versions v ON v.uri = r.uri AND v.cid = r.cid \
         WHERE r.id = ANY($1) AND jsonb_typeof(v.record->'world') = 'string' \
           AND NOT EXISTS (SELECT FROM service.public_post_cutoff \
                           WHERE world = v.record->>'world' AND reads_restricted)",
        include_str!("../post_history/public_links.sql")
    ))
    .bind(ids)
    .fetch_all(conn)
    .await
    .map_err(|_| XrpcError::Internal)?;
    for row in rows {
        if !public.contains(&row.id) {
            row.uri = None;
            row.cid = None;
        }
    }
    Ok(())
}

fn uuid(value: &str) -> Result<Uuid, XrpcError> {
    let id = Uuid::try_parse(value).map_err(|_| invalid())?;
    if id.is_nil() || id.to_string() != value {
        return Err(invalid());
    }
    Ok(id)
}

fn validate(request: &ModerationInput) -> Result<(), XrpcError> {
    let filing = request.action == "report";
    let paging = matches!(request.action.as_str(), "history" | "list");
    if !request.extra.is_empty()
        || filing != request.recipient.is_some()
        || filing != request.subject.is_some()
        || filing != request.reason.is_some()
        || filing != request.op.is_some()
        || (!filing && (request.note.is_some() || request.uri.is_some() || request.cid.is_some()))
        || (!paging && (request.status.is_some() || request.cursor.is_some()))
        || !matches!(
            request.status.as_deref(),
            None | Some("open" | "resolved" | "dismissed")
        )
        || matches!(request.action.as_str(), "read" | "resolve" | "dismiss") != request.id.is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

fn post_by(uri: &str, cid: &str, author: &str) -> bool {
    let Some((repo, path)) = uri.strip_prefix("at://").and_then(|v| v.split_once('/')) else {
        return false;
    };
    repo == author
        && path
            .split_once('/')
            .is_some_and(|(collection, key)| collection == Post::NSID && Tid::decode(key).is_ok())
        && cid.len() <= 128
        && cid.parse::<Cid>().is_ok_and(|value| value.to_string() == cid)
}

pub(super) fn filing(request: &ModerationInput) -> Result<(&str, Uuid), XrpcError> {
    let subject = request.subject.as_deref().ok_or_else(invalid)?;
    if request.recipient.as_deref() != Some("motet") || subject == request.actor || !auth::valid_player_did(subject) {
        return Err(invalid());
    }
    match (request.uri.as_deref(), request.cid.as_deref()) {
        (None, None) => {}
        (Some(uri), Some(cid)) if post_by(uri, cid, subject) => {}
        _ => return Err(invalid()),
    }
    match request.reason.as_deref() {
        Some("rules") if request.uri.is_some() => {}
        Some("harassment" | "sexual" | "spam" | "impersonation" | "danger" | "other") => {}
        _ => return Err(invalid()),
    }
    if request.note.as_deref().is_some_and(|note| {
        note.len() > 8000
            || note.graphemes(true).count() > 2000
            || note.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    }) {
        return Err(invalid());
    }
    let op = uuid(request.op.as_deref().ok_or_else(invalid)?)?;
    Ok((subject, op))
}

async fn submit(conn: &mut PgConnection, moderators: &Moderators, request: &ModerationInput) -> Result<Row, XrpcError> {
    let (subject, op) = filing(request)?;
    let eligible = moderators.0.iter().any(|did| did != &request.actor && did != subject);
    // Test public visibility and insert in the same snapshot. A private Space
    // pin, unadmitted edit, deletion and cutoff all look like a missing post.
    let inserted = sqlx::query_as(concat!(
        "INSERT INTO service.platform_reports (id, reporter, op, subject, uri, cid, reason, note) \
         SELECT $1,$2,$3,$4,$5,$6,$7,$8 WHERE $9 AND ($5::text IS NULL OR EXISTS ( \
            SELECT 1 FROM projection.admitted_posts v JOIN projection.world_dids w ON w.did = v.world_did \
            WHERE v.author = $4 AND v.post_uri = $5 AND v.post_cid = $6 AND NOT v.withheld \
              AND NOT EXISTS (SELECT 1 FROM service.public_post_cutoff c \
                              WHERE c.world = v.world_did AND c.reads_restricted)",
        include_str!("../post_history/public_links.sql"),
        ")) ON CONFLICT (reporter, op) DO NOTHING \
         RETURNING id, subject, uri, cid, reason, status, created_at, closed_at"
    ))
    .bind(Uuid::now_v7())
    .bind(&request.actor)
    .bind(op)
    .bind(subject)
    .bind(&request.uri)
    .bind(&request.cid)
    .bind(&request.reason)
    .bind(&request.note)
    .bind(eligible)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|_| XrpcError::Internal)?;
    if let Some(row) = inserted {
        return Ok(row);
    }
    // A concurrent insert can win after our statement took its snapshot. Read
    // the receipt in a new statement, even if the post has since disappeared.
    let prior: Option<Row> = sqlx::query_as(
        "SELECT id, subject, uri, cid, reason, status, created_at, closed_at, note \
         FROM service.platform_reports WHERE reporter = $1 AND op = $2",
    )
    .bind(&request.actor)
    .bind(op)
    .fetch_optional(conn)
    .await
    .map_err(|_| XrpcError::Internal)?;
    if let Some(row) = prior {
        if row.subject != subject
            || row.uri != request.uri
            || row.cid != request.cid
            || Some(&row.reason) != request.reason.as_ref()
            || row.note != request.note
        {
            return Err(conflict());
        }
        return Ok(Row { note: None, ..row });
    }
    if !eligible {
        return Err(XrpcError::Protocol {
            status: StatusCode::SERVICE_UNAVAILABLE,
            name: "Unavailable",
            message: "No eligible Motet moderator is available.".into(),
        });
    }
    Err(XrpcError::NotFound)
}

async fn page(conn: &mut PgConnection, request: &ModerationInput) -> Result<Vec<Row>, XrpcError> {
    let cursor = request
        .cursor
        .as_deref()
        .map(uuid)
        .transpose()?
        .unwrap_or_else(Uuid::max);
    // UUIDv7 sorts by creation time. A cursor reveals no global sequence or
    // hidden case count. Filter before taking the lookahead row.
    sqlx::query_as(
        "SELECT id, subject, uri, cid, reason, status, created_at, closed_at \
         FROM service.platform_reports WHERE subject <> $1 AND id < $2 \
           AND CASE WHEN $3 THEN reporter = $1 ELSE reporter <> $1 END \
           AND ($4::text IS NULL OR status = $4) ORDER BY id DESC LIMIT $5",
    )
    .bind(&request.actor)
    .bind(cursor)
    .bind(request.action == "history")
    .bind(&request.status)
    .bind(i64::try_from(PAGE + 1).map_err(|_| XrpcError::Internal)?)
    .fetch_all(conn)
    .await
    .map_err(|_| XrpcError::Internal)
}

async fn review(conn: &mut PgConnection, request: &ModerationInput) -> Result<Row, XrpcError> {
    let id = uuid(request.id.as_deref().ok_or_else(invalid)?)?;
    // Never distinguish a conflicted case from an unknown id, even on a
    // decision retry. Reviewers cannot change each other's decisions.
    let row: Row = sqlx::query_as(
        "SELECT id, subject, uri, cid, reason, status, created_at, closed_at, reviewed_by, \
           CASE WHEN $3 THEN reporter END AS reporter, CASE WHEN $3 THEN note END AS note \
         FROM service.platform_reports WHERE id = $1 AND reporter <> $2 AND subject <> $2 FOR UPDATE",
    )
    .bind(id)
    .bind(&request.actor)
    .bind(request.action == "read")
    .fetch_optional(&mut *conn)
    .await
    .map_err(|_| XrpcError::Internal)?
    .ok_or(XrpcError::NotFound)?;
    let status = match request.action.as_str() {
        "resolve" => "resolved",
        "dismiss" => "dismissed",
        "read" => return Ok(row),
        _ => return Err(invalid()),
    };
    if row.status != "open" {
        return if row.status == status && row.reviewed_by.as_ref() == Some(&request.actor) {
            Ok(row)
        } else {
            Err(conflict())
        };
    }
    sqlx::query_as(
        "UPDATE service.platform_reports SET status = $2, reviewed_by = $3, closed_at = now() \
         WHERE id = $1 RETURNING id, subject, uri, cid, reason, status, created_at, closed_at",
    )
    .bind(id)
    .bind(status)
    .bind(&request.actor)
    .fetch_one(conn)
    .await
    .map_err(|_| XrpcError::Internal)
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    subject: String,
    uri: Option<String>,
    cid: Option<String>,
    reason: String,
    status: String,
    created_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    reporter: Option<String>,
    #[sqlx(default)]
    note: Option<String>,
    #[sqlx(default)]
    reviewed_by: Option<String>,
}

impl From<Row> for Report {
    fn from(row: Row) -> Self {
        Self {
            id: row.id.to_string(),
            subject: row.subject,
            uri: row.uri,
            cid: row.cid,
            reason: row.reason,
            status: row.status,
            created_at: row.created_at.to_rfc3339(),
            closed_at: row.closed_at.map(|time| time.to_rfc3339()),
            reporter: row.reporter,
            note: row.note,
            extra: serde_json::Map::new(),
        }
    }
}
