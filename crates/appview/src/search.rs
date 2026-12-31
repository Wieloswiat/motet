//! Search never consults a session, private Space, cast or historical profile.

use std::sync::Arc;

use axum::response::Response;
use chrono::NaiveDate;
use motet_lexicons::at_motet_pilot_search::{self, Hit, SearchOutput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Map;
use sqlx::types::Json;

use crate::api::{
    State, database_error, invalid, limit, optional_param, scene_response, valid_did, valid_handle, validate_params,
};
use crate::world_details::with_public_posts;

const SEARCH: Method = Method {
    nsid: at_motet_pilot_search::NSID,
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};
const WINDOW: usize = 1000;

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(SEARCH, search)
}

fn text<'a>(input: &'a Input, name: &str, max: usize) -> Result<Option<&'a str>, XrpcError> {
    let raw = optional_param(input, name).unwrap_or_default();
    if raw.len() > max || raw.contains(char::is_control) {
        return Err(invalid(name));
    }
    let value = raw.trim();
    Ok((!value.is_empty()).then_some(value))
}

fn account<'a>(input: &'a Input, name: &str) -> Result<Option<&'a str>, XrpcError> {
    let Some(value) = text(input, name, 2048)? else {
        return Ok(None);
    };
    if valid_did(value) {
        return Ok(Some(value));
    }
    let handle = value.strip_prefix('@').unwrap_or(value);
    if handle.eq_ignore_ascii_case("handle.invalid") || !valid_handle(handle) {
        return Err(invalid(name));
    }
    Ok(Some(handle))
}

pub(crate) fn flag(input: &Input, name: &str, default: bool) -> Result<bool, XrpcError> {
    optional_param(input, name).map_or(Ok(default), |s| s.parse().map_err(|_| invalid(name)))
}

fn date<'a>(input: &'a Input, name: &str) -> Result<Option<&'a str>, XrpcError> {
    let raw = optional_param(input, name);
    if raw.is_some_and(|s| s.len() != 10 || NaiveDate::parse_from_str(s, "%Y-%m-%d").is_err()) {
        return Err(invalid(name));
    }
    Ok(raw)
}

fn choices(input: &Input, name: &str, max: usize) -> Result<Option<Vec<String>>, XrpcError> {
    let Some(raw) = text(input, name, max)? else {
        return Ok(None);
    };
    let mut list = Vec::new();
    for value in raw.split(',').map(str::trim) {
        if list.len() == 12 || value.is_empty() {
            return Err(invalid(name));
        }
        list.push(value.to_lowercase());
    }
    Ok(Some(list))
}

pub(crate) struct Filters<'a> {
    pub(crate) world: Option<&'a str>,
    pub(crate) terms: Vec<&'a str>,
    pub(crate) genres: Option<Vec<String>>,
    pub(crate) languages: Option<Vec<String>>,
}

impl<'a> Filters<'a> {
    pub(crate) fn parse(input: &'a Input, exact_default: bool) -> Result<Self, XrpcError> {
        let query = text(input, "q", 2048)?;
        let terms = if flag(input, "exact", exact_default)? {
            query.into_iter().collect()
        } else {
            query
                .unwrap_or_default()
                .split_whitespace()
                .take(17)
                .collect::<Vec<_>>()
        };
        if terms.len() > 16 {
            return Err(invalid("q"));
        }
        Ok(Self {
            world: account(input, "world")?,
            terms,
            genres: choices(input, "genre", 2048)?,
            languages: choices(input, "language", 512)?,
        })
    }
}

async fn search(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(
        &input,
        &[
            "kind",
            "q",
            "world",
            "genre",
            "language",
            "by",
            "character",
            "lane",
            "from",
            "to",
            "exact",
            "archived",
            "spoilers",
            "sort",
            "limit",
            "cursor",
        ],
    )?;
    let kind = optional_param(&input, "kind")
        .filter(|s| matches!(*s, "posts" | "scenes" | "characters" | "people" | "lore"))
        .ok_or_else(|| invalid("kind"))?;
    let filters = Filters::parse(&input, false)?;
    let lane = optional_param(&input, "lane");
    if !matches!(lane, None | Some("ic" | "ooc")) {
        return Err(invalid("lane"));
    }
    let sort = optional_param(&input, "sort").unwrap_or("relevance");
    if !matches!(sort, "relevance" | "newest" | "oldest") {
        return Err(invalid("sort"));
    }
    let (from, to) = (date(&input, "from")?, date(&input, "to")?);
    if from.zip(to).is_some_and(|(start, end)| start > end) {
        return Err(invalid("from"));
    }
    let offset = optional_param(&input, "cursor")
        .unwrap_or("0")
        .parse::<usize>()
        .ok()
        .filter(|n| *n < WINDOW)
        .ok_or_else(|| invalid("cursor"))?;
    let limit = limit(&input)?;
    if limit > 50 {
        return Err(invalid("limit"));
    }
    let limit = limit.min(WINDOW - offset);
    let mut hits = sqlx::query_scalar::<_, Json<Hit>>(with_public_posts!(concat!(
        ", lore_scope AS (SELECT * FROM worlds WHERE $1::text = 'lore') ",
        include_str!("lore/pages.sql"),
        include_str!("search.sql")
    )))
    .bind(kind)
    .bind(filters.world)
    .bind(filters.genres)
    .bind(filters.languages)
    .bind(account(&input, "by")?)
    .bind(text(&input, "character", 640)?)
    .bind(lane)
    .bind(from)
    .bind(to)
    .bind(flag(&input, "archived", true)?)
    .bind(flag(&input, "spoilers", false)?)
    .bind(filters.terms)
    .bind(sort)
    .bind(i64::try_from(limit + 1).map_err(|_| XrpcError::Internal)?)
    .bind(i64::try_from(offset).map_err(|_| XrpcError::Internal)?)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| database_error(&e))?;
    let cursor = (hits.len() > limit && offset + limit < WINDOW).then(|| (offset + limit).to_string());
    hits.truncate(limit);
    Ok(scene_response(SearchOutput {
        hits: hits.into_iter().map(|Json(hit)| hit).collect(),
        cursor,
        extra: Map::new(),
    }))
}
