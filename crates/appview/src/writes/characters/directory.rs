//! Public appearances come only from the same player's admitted in-character posts.

use std::sync::Arc;

use atproto_record::tid::Tid;
use axum::response::Response;
use chrono::{DateTime, Utc};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_character::Character;
use motet_lexicons::at_motet_pilot_listworldcharacters::{self, Appearance, Entry, ListWorldCharactersOutput};
use motet_xrpc::server::Input;
use motet_xrpc::{Caller, Method, XrpcError};
use serde_json::Map;
use sqlx::types::Json;

use super::{PUBLIC, Published};
use crate::api::{self, State, invalid, optional_param, valid_did, valid_handle};
use crate::world_details::with_worlds;

pub(super) const LIST: Method = Method {
    nsid: at_motet_pilot_listworldcharacters::NSID,
    ..PUBLIC
};
const PAGE: usize = 24;

#[derive(sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    record: Published,
    author: String,
    handle: Option<String>,
    display_name: Option<String>,
    posts: i64,
    scene_count: i64,
    first_at: DateTime<Utc>,
    last_at: DateTime<Utc>,
    scenes: Option<Json<Vec<Appearance>>>,
}

impl Row {
    fn entry(self) -> Option<Entry> {
        if !valid_did(&self.author) {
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
            first_at: self.first_at.to_rfc3339(),
            last_at: self.last_at.to_rfc3339(),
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
    let offset = optional_param(&input, "cursor")
        .unwrap_or("0")
        .parse::<u32>()
        .map_err(|_| invalid("cursor"))?;
    let page_size = i64::try_from(PAGE).map_err(|_| XrpcError::Internal)?;
    let mut rows = sqlx::query_as::<_, Row>(with_worlds!(include_str!("directory.sql")))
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
