//! Public characters live in the player's own repo. A card names one exact version.

mod changes;
mod directory;
mod portrait;

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use atproto_record::tid::Tid;
use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, SecondsFormat};
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_createcharacter::{self as create_character, CreateCharacterInput};
use motet_lexicons::at_motet_pilot_listcharacters::{self as list_characters, Card, ListCharactersOutput};
use motet_lexicons::{Record as _, at_motet_pilot_getcharacter, at_motet_pilot_getpubliccharacter};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{self, State};
use crate::auth::pds::{AccountRepo, PdsClient, PdsError, supports_portrait};
use crate::auth::store::SessionRef;

const PAGE_SIZE: usize = 20;
const CREATE: Method = Method {
    nsid: create_character::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    // Leave room for JSON escapes, including six bytes per ASCII character.
    max_body: 160 * 1024 + portrait::MAX_ENCODED,
};
const LIST: Method = Method {
    nsid: list_characters::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const GET: Method = Method {
    nsid: at_motet_pilot_getcharacter::NSID,
    ..LIST
};

const PUBLIC: Method = Method {
    nsid: at_motet_pilot_getpubliccharacter::NSID,
    access: Access::Public,
    ..LIST
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    changes::register(service)
        .method(CREATE, create)
        .method(LIST, list)
        .method(GET, get)
        .method(PUBLIC, public)
        .method(portrait::GET, portrait::get)
        .method(directory::MANAGE, directory::manage)
        .method(directory::LIST, directory::list)
}

fn upstream() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "Could not confirm character records with your account host.".into(),
    }
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("Invalid character request.".into())
}

fn valid_character(value: &Value) -> Result<bool, XrpcError> {
    let catalog = motet_lexicons::catalog().map_err(|_| XrpcError::Internal)?;
    Ok(value.get("$type").and_then(Value::as_str) == Some(Character::NSID)
        && value
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| !name.trim().is_empty() && !name.contains(char::is_control))
        && validate_record(Character::NSID, value, catalog, ValidateFlags::empty()).is_ok())
}

fn record_cid(record: &Value) -> Result<String, XrpcError> {
    if !valid_character(record)? {
        return Err(invalid());
    }
    Ok(compute_cid_from_json(record).map_err(|_| invalid())?.to_string())
}

fn prepare(did: &str, body: &[u8]) -> Result<(Card, Value, Option<String>), XrpcError> {
    let input: CreateCharacterInput = serde_json::from_slice(body).map_err(|_| invalid())?;
    if input.author != did {
        return Err(XrpcError::AuthRequired);
    }
    if !input.extra.is_empty()
        || input
            .sheet
            .as_ref()
            .is_some_and(|sheet| !sheet.extra.is_empty() || !sheet.valid_custom())
    {
        return Err(invalid());
    }
    // A retry after a lost response must produce the original CID, including createdAt.
    let tid = Tid::decode(&input.op).map_err(|_| invalid())?;
    let micros = i64::try_from(tid.timestamp_micros()).map_err(|_| invalid())?;
    let created_at = DateTime::from_timestamp_micros(micros)
        .ok_or_else(invalid)?
        .to_rfc3339_opts(SecondsFormat::Micros, true);
    let mut record = json!({"$type": Character::NSID, "name": input.name, "createdAt": created_at});
    let fields = record.as_object_mut().ok_or(XrpcError::Internal)?;
    if let Some(summary) = &input.summary {
        fields.insert("summary".into(), json!(summary));
    }
    if let Some(sheet) = &input.sheet {
        fields.insert("sheet".into(), json!(sheet));
    }
    let card = Card {
        uri: format!("at://{did}/{}/{}", Character::NSID, input.op),
        cid: record_cid(&record)?,
        has_portrait: None,
        created_at,
        rkey: input.op,
        name: input.name,
        summary: input.summary,
        sheet: input.sheet,
        extra: input.extra,
    };
    Ok((card, record, input.portrait_jpeg))
}

fn pds_error(error: &PdsError) -> XrpcError {
    match error {
        PdsError::Session | PdsError::Refresh | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            XrpcError::Protocol {
                status: StatusCode::FORBIDDEN,
                name: "OAuthSessionRequired",
                message: "Sign in again to access your cards at your current account host.".into(),
            }
        }
        _ => upstream(),
    }
}

async fn repository<'a>(
    state: &'a State,
    caller: &Caller,
    input: &'a Input,
    session: SessionRef,
    did: &str,
) -> Result<AccountRepo<'a>, XrpcError> {
    match caller {
        Caller::AppviewSession { .. } => state.auth.account_repo(&input.headers, did).await,
        Caller::Service { .. } => state.auth.service_repo(session, did).await,
        _ => return Err(XrpcError::AuthRequired),
    }
    .map_err(|error| pds_error(&error))
}

async fn create(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let (mut card, mut record, jpeg) = prepare(&did, &input.body)?;
    let edit = portrait::Edit::parse(&caller, &input.headers, &did, jpeg, false)?;
    let repo = repository(&state, &caller, &input, session, &did).await?;
    if let Some(edit) = edit {
        card.cid = edit.apply(&repo, &mut record).await?;
        card.has_portrait = Some(true);
    }
    repo.ensure_current().await.map_err(|error| pds_error(&error))?;
    let written = repo.create(Character::NSID, &card.rkey, record).await;
    // Once dispatched, a lost confirmation must not look like permission to
    // discard the original operation and publish a new card without the portrait.
    repo.ensure_current().await.map_err(|_| upstream())?;
    if !written.is_ok_and(|reply| {
        reply.get("uri").and_then(Value::as_str) == Some(&card.uri)
            && reply.get("cid").and_then(Value::as_str) == Some(&card.cid)
    }) {
        // Both a lost reply and a duplicate key require exact read-back, never an update.
        let reply = current(&repo, &card.rkey).await.map_err(|_| upstream())?;
        let existing = confirmed_card(reply, &did, &card.rkey)?;
        if existing.cid != card.cid {
            return Err(XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "CharacterConflict",
                message: "Another character already uses this record key.".into(),
            });
        }
    }
    Ok(Json(card).into_response())
}

#[derive(Deserialize, sqlx::FromRow)]
pub(crate) struct Published {
    uri: String,
    cid: String,
    value: Value,
}

impl Published {
    fn checked_key(&self, did: &str) -> Result<&str, XrpcError> {
        let Some((repo, path)) = self.uri.strip_prefix("at://").and_then(|path| path.split_once('/')) else {
            return Err(upstream());
        };
        let (collection, rkey) = path.split_once('/').ok_or_else(upstream)?;
        if repo != did
            || collection != Character::NSID
            || Tid::decode(rkey).is_err()
            || !valid_character(&self.value)?
            || compute_cid_from_json(&self.value).map_err(|_| upstream())?.to_string() != self.cid
        {
            return Err(upstream());
        }
        Ok(rkey)
    }

    pub(crate) fn card(self, did: &str) -> Result<Card, XrpcError> {
        if self.value.get("labels").is_some() {
            return Err(XrpcError::NotFound);
        }
        self.own_card(did)
    }

    fn own_card(self, did: &str) -> Result<Card, XrpcError> {
        let rkey = self.checked_key(did)?.to_owned();
        let Self { uri, cid, value } = self;
        let record: Character = serde_json::from_value(value).map_err(|_| upstream())?;
        if record.sheet.as_ref().is_some_and(|sheet| !sheet.valid_custom()) {
            return Err(upstream());
        }
        Ok(Card {
            rkey,
            uri,
            cid,
            created_at: record.created_at,
            has_portrait: record.portrait.as_ref().map(supports_portrait),
            name: record.name,
            summary: record.summary,
            sheet: record.sheet.map(|mut sheet| {
                sheet.extra.clear();
                sheet
            }),
            extra: Map::new(),
        })
    }
}

fn confirmed_card(reply: Value, did: &str, rkey: &str) -> Result<Card, XrpcError> {
    let record: Published = serde_json::from_value(reply).map_err(|_| upstream())?;
    let card = record.own_card(did)?;
    if card.rkey != rkey {
        return Err(upstream());
    }
    Ok(card)
}

/// Resolve the player's own current record before referencing it in a post.
pub(super) async fn read(pds: &PdsClient, session: &SessionRef, did: &str, rkey: &str) -> Result<Card, XrpcError> {
    Tid::decode(rkey).map_err(|_| invalid())?;
    let reply = pds
        .get_current_record_by_ref(session, did, Character::NSID, rkey)
        .await
        .map_err(|_| upstream())?
        .ok_or(XrpcError::NotFound)?;
    confirmed_card(reply, did, rkey)
}

async fn current(repo: &AccountRepo<'_>, rkey: &str) -> Result<Value, XrpcError> {
    let reply = repo
        .read(Character::NSID, rkey)
        .await
        .map_err(|error| pds_error(&error))?;
    // The former host cannot establish absence or a version conflict after a move.
    repo.ensure_current().await.map_err(|error| pds_error(&error))?;
    reply.ok_or(XrpcError::NotFound)
}

async fn get(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let rkey = match input.params.as_slice() {
        [(name, value)] if name == "rkey" => value,
        _ => return Err(invalid()),
    };
    Tid::decode(rkey).map_err(|_| invalid())?;
    let repo = repository(&state, &caller, &input, session, &did).await?;
    let card = confirmed_card(current(&repo, rkey).await?, &did, rkey)?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(card)).into_response())
}

fn public_key(input: &Input) -> Result<(&str, &str), XrpcError> {
    let author = api::optional_param(input, "author")
        .filter(|did| api::valid_did(did))
        .ok_or_else(invalid)?;
    let rkey = api::optional_param(input, "rkey").ok_or_else(invalid)?;
    Tid::decode(rkey).map_err(|_| invalid())?;
    Ok((author, rkey))
}

async fn public_record(state: &State, author: &str, rkey: &str, pin: Option<&str>) -> Result<Published, XrpcError> {
    // Never use history to fill a missing public sheet. Before fetching a portrait,
    // require a positive account status as well as an exact card pin.
    sqlx::query_as(
        "SELECT r.uri, r.cid, r.record AS value FROM projection.records r \
         LEFT JOIN projection.accounts a USING (did) \
         WHERE r.uri = $1 AND r.did = $2 AND r.collection = $3 AND r.cid IS NOT NULL \
           AND NOT (r.record ? 'labels') AND a.active IS DISTINCT FROM false \
           AND ($4::text IS NULL OR (a.active AND r.cid = $4))",
    )
    .bind(format!("at://{author}/{}/{rkey}", Character::NSID))
    .bind(author)
    .bind(Character::NSID)
    .bind(pin)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| api::database_error(&error))?
    .ok_or(XrpcError::NotFound)
}

async fn public(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    api::validate_params(&input, &["author", "rkey"])?;
    let (author, rkey) = public_key(&input)?;
    Ok(api::scene_response(current_public_card(&state, author, rkey).await?))
}

pub(super) async fn current_public_card(state: &State, author: &str, rkey: &str) -> Result<Card, XrpcError> {
    public_record(state, author, rkey, None)
        .await?
        .card(author)
        .map_err(|_| XrpcError::NotFound)
}

#[derive(Deserialize)]
struct Page {
    cursor: Option<String>,
    records: Vec<Published>,
}

fn valid_cursor(cursor: &str) -> bool {
    (1..=512).contains(&cursor.len()) && !cursor.contains(char::is_control)
}

async fn list(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (did, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    let cursor = match input.params.as_slice() {
        [] => None,
        [(name, value)] if name == "cursor" && valid_cursor(value) => Some(value.as_str()),
        _ => return Err(invalid()),
    };
    let repo = repository(&state, &caller, &input, session, &did).await?;
    let reply = repo
        .list(Character::NSID, PAGE_SIZE, cursor)
        .await
        .map_err(|error| pds_error(&error))?;
    let page: Page = serde_json::from_value(reply).map_err(|_| upstream())?;
    if page.records.len() > PAGE_SIZE
        || page
            .cursor
            .as_deref()
            .is_some_and(|next| !valid_cursor(next) || Some(next) == cursor)
    {
        return Err(upstream());
    }
    let mut characters = Vec::with_capacity(page.records.len());
    for record in page.records {
        let card = record.own_card(&did)?;
        if characters.iter().any(|other: &Card| other.uri == card.uri) {
            return Err(upstream());
        }
        characters.push(card);
    }
    let output = ListCharactersOutput {
        characters,
        cursor: page.cursor,
        extra: Map::new(),
    };
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(output)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DID: &str = "did:plc:abcdefghijklmnopqrstuvwx";
    const OTHER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";

    fn draft(name: &str, summary: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({"author": DID, "op": "3jzfcijpj2z2a", "name": name, "summary": summary}))
            .expect("JSON draft")
    }

    /// Regenerating `createdAt` after a timeout would make the original record look like a conflict.
    #[test]
    fn retry_recovers_only_the_same_version_for_the_same_player() {
        let input = draft("Tern", "Navigator");
        let (first, record, _) = prepare(DID, &input).expect("first attempt");
        assert_eq!(prepare(OTHER, &input), Err(XrpcError::AuthRequired));
        let (retry, _, _) = prepare(DID, &input).expect("retry");
        let published = || Published {
            uri: first.uri.clone(),
            cid: first.cid.clone(),
            value: record.clone(),
        };
        assert_eq!(published().card(DID), Ok(retry));
        assert!(published().card(OTHER).is_err());
        let mut changed = published();
        changed.value["summary"] = json!("Pilot");
        assert!(changed.card(DID).is_err());
    }

    /// Accepting arbitrary nested fields would let a client publish undisplayed notes by accident.
    #[test]
    fn only_known_public_details_are_part_of_a_new_character() {
        let publish = |sheet| {
            let mut input: Value = serde_json::from_slice(&draft("Tern", "Navigator")).unwrap();
            input["sheet"] = sheet;
            prepare(DID, &serde_json::to_vec(&input).unwrap())
        };
        assert!(publish(json!({"secret":"notes"})).is_err());
        assert!(publish(json!({"epithet":"🌊".repeat(81)})).is_err());
        let (card, record, _) = publish(json!({"epithet":"Wanderer"})).unwrap();
        assert_eq!(record["sheet"]["epithet"], "Wanderer");
        assert_eq!(card.sheet.unwrap().epithet.as_deref(), Some("Wanderer"));
    }

    /// Counting code points would reject combining accents and undercount summary bytes.
    #[test]
    fn a_character_must_fit_both_the_grapheme_and_byte_limits() {
        let name = "e\u{301}".repeat(64);
        let summary = "🌊".repeat(2048);
        assert!(prepare(DID, &draft(&name, &summary)).is_ok());
        assert!(prepare(DID, &draft(&format!("{name}x"), "")).is_err());
        assert!(prepare(DID, &draft("A", &format!("{summary}x"))).is_err());
        assert!(prepare(DID, &draft("   ", "")).is_err());
    }
}
