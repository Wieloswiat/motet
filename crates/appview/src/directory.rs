//! World cards come only from the public projection, never a private roster.

use std::sync::Arc;

use axum::response::Response;
use motet_lexicons::{at_motet_pilot_listmyworlds, at_motet_pilot_searchworlds};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Serialize;
use sqlx::PgPool;

use crate::api::{
    State, World, database_error, invalid, limit, optional_param, scene_response, valid_did, validate_params,
};
use crate::auth;

const SEARCH: Method = Method {
    nsid: at_motet_pilot_searchworlds::NSID,
    kind: Kind::Query,
    access: Access::Public,
    max_body: 0,
};
const MINE: Method = Method {
    nsid: at_motet_pilot_listmyworlds::NSID,
    access: Access::AppviewSession,
    ..SEARCH
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(SEARCH, search).method(MINE, mine)
}

async fn search(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(&input, &["q", "limit", "cursor"])?;
    let query = optional_param(&input, "q").unwrap_or_default();
    if query.len() > 2048 || query.contains(char::is_control) {
        return Err(invalid("q"));
    }
    // strpos treats user punctuation literally. A public scene may be the only
    // evidence of a World, so exclude restricted history even from browsing.
    page(
        &state.pool,
        &input,
        "SELECT did, handle, CASE WHEN octet_length(display_name) <= 640 THEN display_name END AS display_name \
         FROM projection.worlds w \
         WHERE did COLLATE \"C\" > $2 AND NOT EXISTS ( \
             SELECT 1 FROM service.public_post_cutoff WHERE world = w.did AND reads_restricted) \
           AND ($1 = '' OR strpos(lower(did), lower($1)) > 0 \
             OR strpos(lower('@' || handle), lower($1)) > 0 \
             OR (octet_length(display_name) <= 640 AND strpos(lower(display_name), lower($1)) > 0)) \
         ORDER BY did COLLATE \"C\" LIMIT $3",
        query.trim(),
    )
    .await
}

async fn mine(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = auth::account_did(&caller)?;
    validate_params(&input, &["limit", "cursor"])?;
    // Start from the author's indexed posts, including earlier versions. A World
    // can name anyone in a cast. Require an exact, still-visible admission instead.
    page(
        &state.pool,
        &input,
        "WITH candidates AS ( \
             SELECT DISTINCT record->>'world' AS did FROM projection.posts \
             WHERE author = $1 AND jsonb_typeof(record->'world') = 'string' \
         ) \
         SELECT w.did, handle, CASE WHEN octet_length(display_name) <= 640 THEN display_name END AS display_name \
         FROM candidates c JOIN projection.worlds w USING (did) \
         JOIN LATERAL ( \
             SELECT 1 FROM projection.admitted_posts WHERE world_did = c.did AND author = $1 LIMIT 1 \
         ) admitted ON true \
         WHERE w.did COLLATE \"C\" > $2 AND NOT EXISTS ( \
             SELECT 1 FROM service.public_post_cutoff WHERE world = w.did AND reads_restricted) \
         ORDER BY w.did COLLATE \"C\" LIMIT $3",
        author,
    )
    .await
}

#[derive(Serialize)]
struct Page<'a> {
    worlds: &'a [World],
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
}

async fn page(pool: &PgPool, input: &Input, sql: &'static str, filter: &str) -> Result<Response, XrpcError> {
    let limit = limit(input)?;
    let cursor = optional_param(input, "cursor");
    if cursor.is_some_and(|did| !valid_did(did)) {
        return Err(invalid("cursor"));
    }
    let mut worlds: Vec<World> = sqlx::query_as(sql)
        .bind(filter)
        .bind(cursor.unwrap_or_default())
        .bind(i64::try_from(limit + 1).map_err(|_| XrpcError::Internal)?)
        .fetch_all(pool)
        .await
        .map_err(|error| database_error(&error))?;
    let cursor = if worlds.len() > limit {
        worlds.pop();
        worlds.last().map(|world| world.did.as_str())
    } else {
        None
    };
    Ok(scene_response(Page {
        worlds: &worlds,
        cursor,
    }))
}
