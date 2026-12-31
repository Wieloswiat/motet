//! World cards come only from the public projection, never a private roster.

use std::sync::Arc;

use axum::response::Response;
use motet_lexicons::at_motet_pilot_querydefs::World;
use motet_lexicons::{at_motet_pilot_listmyworlds, at_motet_pilot_searchworlds};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Serialize;
use sqlx::PgPool;

use crate::api::{State, database_error, invalid, limit, optional_param, scene_response, valid_did, validate_params};
use crate::world_details::{WorldRow, with_public_posts, with_worlds};
use crate::{auth, search};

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
    search::register(service).method(SEARCH, search).method(MINE, mine)
}

async fn search(state: Arc<State>, _caller: Caller, input: Input) -> Result<Response, XrpcError> {
    validate_params(
        &input,
        &[
            "q", "limit", "cursor", "world", "genre", "language", "exact", "archived",
        ],
    )?;
    page(&state.pool, &input, None).await
}

async fn mine(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = auth::account_did(&caller)?;
    validate_params(&input, &["limit", "cursor"])?;
    page(&state.pool, &input, Some(author)).await
}

#[derive(Serialize)]
struct Page<'a> {
    worlds: &'a [World],
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
}

// A World can name anyone in a cast. Start from the author's posts (including
// old versions) and require an exact, still-visible admission instead.
const PARTICIPATION: &str = with_public_posts!(concat!(
    include_str!("inbox/visible.sql"),
    r#"
    , candidates AS (
        SELECT DISTINCT record->>'world' AS did FROM projection.posts
        WHERE author = $3 AND jsonb_typeof(record->'world') = 'string'
    )
    SELECT did, handle, display_name, description, join_policy, config::text AS config
    FROM candidates c JOIN worlds w USING (did)
    JOIN LATERAL (
        SELECT 1 FROM visible_posts WHERE world_did = c.did AND author = $3 LIMIT 1
    ) admitted ON true
    WHERE w.did COLLATE "C" > $1 AND NOT w.restricted
    ORDER BY w.did COLLATE "C" LIMIT $2"#
));

// Match literal terms (including punctuation), never a user-supplied SQL pattern.
const DIRECTORY: &str = with_worlds!(
    r#"
    SELECT did, handle, display_name, description, join_policy, config::text AS config FROM worlds
    WHERE did COLLATE "C" > $1 AND NOT restricted
      AND ($3::text IS NULL OR did = $3 OR lower(handle) = lower($3))
      AND ($4::text[] IS NULL OR lower(config->>'genre') = ANY($4))
      AND ($5::text[] IS NULL OR lower(config->>'language') = ANY($5))
      AND ($7 OR config->>'archived' IS DISTINCT FROM 'true')
      AND NOT EXISTS (
          SELECT FROM unnest($6::text[]) term
          WHERE strpos(lower(concat_ws(chr(10), did, '@' || handle, display_name, description,
                    config->>'genre', config->>'system', config#>>'{recruiting,title}',
                    config#>>'{recruiting,notice}')), lower(term)) = 0
      )
    ORDER BY did COLLATE "C" LIMIT $2"#
);

async fn page(pool: &PgPool, input: &Input, author: Option<&str>) -> Result<Response, XrpcError> {
    let limit = limit(input)?;
    let cursor = optional_param(input, "cursor");
    if cursor.is_some_and(|did| !valid_did(did)) {
        return Err(invalid("cursor"));
    }
    let query = sqlx::query_as::<_, WorldRow>(if author.is_some() { PARTICIPATION } else { DIRECTORY })
        .bind(cursor.unwrap_or_default())
        .bind(i64::try_from(limit + 1).map_err(|_| XrpcError::Internal)?);
    let query = if let Some(author) = author {
        query.bind(author)
    } else {
        let filters = search::Filters::parse(input, true)?;
        query
            .bind(filters.world)
            .bind(filters.genres)
            .bind(filters.languages)
            .bind(filters.terms)
            .bind(search::flag(input, "archived", true)?)
    };
    let rows = query.fetch_all(pool).await.map_err(|error| database_error(&error))?;
    let more = rows.len() > limit;
    let worlds: Vec<World> = rows.into_iter().take(limit).map(World::from).collect();
    let cursor = if more {
        worlds.last().map(|world| world.did.as_str())
    } else {
        None
    };
    Ok(scene_response(Page {
        worlds: &worlds,
        cursor,
    }))
}
