//! A player can list a card before posting. Only admitted posts count as appearances.

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use atproto_record::tid::Tid;
use axum::response::Response;
use chrono::{DateTime, Utc};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_listworldcharacters::{self, Appearance, Entry, ListWorldCharactersOutput};
use motet_lexicons::at_motet_pilot_worldcharacter::WorldCharacter;
use motet_lexicons::{at_motet_pilot_managecharacter as manage, at_motet_pilot_play_managecharacter as host};
use motet_xrpc::server::Input;
use motet_xrpc::{Caller, Method, XrpcError};
use serde_json::{Map, Value};
use sqlx::types::Json;

use super::{CREATE, PUBLIC, Published, upstream};
use crate::api::{self, State, invalid, optional_param, valid_did, valid_handle};
use crate::world_details::with_public_posts;
use crate::writes::post::decode_input;
use crate::writes::world::management;

pub(super) const LIST: Method = Method {
    nsid: at_motet_pilot_listworldcharacters::NSID,
    ..PUBLIC
};
pub(super) const MANAGE: Method = Method {
    nsid: manage::NSID,
    max_body: 8192,
    ..CREATE
};
const PAGE: usize = 24;

pub(super) async fn manage(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: manage::ManageCharacterInput = decode_input(&input, "invalid character listing")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let request = host::ManageCharacterInput {
        action: form.action,
        world: form.world,
        author: form.author,
        rkey: form.rkey,
        op: form.op,
        swap_record: form.swap_record,
        extra: form.extra,
    };
    if !request.valid(&form.actor) {
        return Err(super::invalid());
    }
    if request.action == "add" {
        // Tap may not have seen a just-published card. An owner read alone
        // would also accept a labelled card that public readers cannot see.
        let repo = super::repository(&state, &caller, &input, session.reference, &request.author).await?;
        let current = super::current(&repo, &request.rkey).await?;
        let record: Published = serde_json::from_value(current).map_err(|_| upstream())?;
        if record.card(&request.author)?.rkey != request.rkey {
            return Err(upstream());
        }
    }
    let reply = management::send(&state, &session, &request.world, host::NSID, &request).await?;
    let reply: host::ManageCharacterOutput = serde_json::from_value(reply).map_err(|_| upstream())?;
    if !reply.extra.is_empty()
        || reply.world != request.world
        || reply.author != request.author
        || reply.rkey != request.rkey
        || reply.listing_cid.is_some() != (request.action == "add")
        || reply
            .listing_cid
            .as_deref()
            .is_some_and(|s| s.parse::<atproto_dasl::Cid>().is_err())
    {
        return Err(upstream());
    }
    Ok(api::scene_response(reply))
}

#[derive(sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    record: Published,
    author: String,
    handle: Option<String>,
    display_name: Option<String>,
    posts: i64,
    scene_count: i64,
    first_at: Option<DateTime<Utc>>,
    last_at: Option<DateTime<Utc>>,
    listing_cid: Option<String>,
    listing: Option<Value>,
    scenes: Option<Json<Vec<Appearance>>>,
}

fn valid_listing(record: &Value, cid: &str) -> bool {
    let Ok(catalog) = motet_lexicons::catalog() else {
        return false;
    };
    validate_record(WorldCharacter::NSID, record, catalog, ValidateFlags::empty()).is_ok()
        && compute_cid_from_json(record).is_ok_and(|computed| computed.to_string() == cid)
}

impl Row {
    fn entry(self) -> Option<Entry> {
        if !valid_did(&self.author) {
            return None;
        }
        // A bad listing must neither supply a version to remove nor hide admitted play.
        let listing_cid = self
            .listing_cid
            .filter(|cid| self.listing.is_some_and(|record| valid_listing(&record, cid)));
        if listing_cid.is_none() && self.posts == 0 {
            return None;
        }
        Some(Entry {
            card: self.record.card(&self.author).ok()?,
            author: self.author,
            handle: self
                .handle
                .filter(|s| valid_handle(s) && !s.eq_ignore_ascii_case("handle.invalid")),
            display_name: self
                .display_name
                .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control)),
            posts: self.posts,
            scene_count: self.scene_count,
            listing_cid,
            first_at: self.first_at.map(|time| time.to_rfc3339()),
            last_at: self.last_at.map(|time| time.to_rfc3339()),
            extra: Map::new(),
        })
    }
}

pub(super) async fn list(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    api::validate_params(&input, &["world", "author", "rkey", "q", "cursor"])?;
    let world = optional_param(&input, "world")
        .filter(|s| valid_did(s))
        .ok_or_else(|| invalid("world"))?;
    let author = optional_param(&input, "author");
    if author.is_some_and(|s| !valid_did(s)) {
        return Err(invalid("author"));
    }
    let query = optional_param(&input, "q");
    if query.is_some_and(|q| q.len() > 640 || q.contains(char::is_control)) {
        return Err(invalid("q"));
    }
    let uri = match (author, optional_param(&input, "rkey")) {
        (_, None) => None,
        (Some(did), Some(key)) if query.is_none() && Tid::decode(key).is_ok() => {
            Some(format!("at://{did}/{}/{key}", Character::NSID))
        }
        _ => return Err(invalid("rkey")),
    };
    let cursor = optional_param(&input, "cursor").unwrap_or("0");
    if cursor.len() > 32 || !cursor.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid("cursor"));
    }
    let offset = cursor.parse::<u32>().map_err(|_| invalid("cursor"))?;
    let page_size = i64::try_from(PAGE).map_err(|_| XrpcError::Internal)?;
    let mut rows = sqlx::query_as::<_, Row>(with_public_posts!(include_str!("directory.sql")))
        .bind(world)
        .bind(author)
        .bind(uri.as_deref())
        .bind(query)
        .bind(page_size + 1)
        .bind(i64::from(offset))
        .fetch_all(&state.pool)
        .await
        .map_err(|error| api::database_error(&error))?;
    let mut scenes = None;
    let mut more = rows.len() > PAGE;
    rows.truncate(PAGE);
    if uri.is_some() {
        scenes = rows
            .first_mut()
            .and_then(|row| row.scenes.take())
            .map(|Json(mut page)| {
                more = page.len() > PAGE;
                page.truncate(PAGE);
                page
            });
    }
    let characters: Vec<_> = rows.into_iter().filter_map(Row::entry).collect();
    // Never return scene metadata if the current card failed validation.
    if uri.is_some() && characters.is_empty() {
        return Err(XrpcError::NotFound);
    }
    Ok(api::scene_response(ListWorldCharactersOutput {
        characters,
        scenes,
        cursor: more.then(|| (i64::from(offset) + page_size).to_string()),
        extra: Map::new(),
    }))
}
