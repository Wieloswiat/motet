//! Browser-only account hints. Only an explicit resolution may select a player by handle.

mod hosted;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use atproto_identity::resolve::{InputType, parse_input};
use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use super::Server;
pub(super) use hosted::Directory;

const SUGGESTIONS: usize = 6;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Search {
    Suggest { query: String },
    Labels { dids: Vec<String> },
    Resolve { query: String },
    Bluesky { query: String },
}

#[derive(Deserialize, Serialize, sqlx::FromRow)]
pub(super) struct Player {
    did: String,
    handle: String,
}

pub(crate) fn valid_did(did: &str) -> bool {
    did.len() <= 512 && matches!(parse_input(did), Ok(InputType::Plc(id) | InputType::Web(id)) if id == did)
}

fn valid_prefix(query: &str) -> bool {
    (2..=253).contains(&query.len())
        && query
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

fn valid_hint(player: &Player) -> bool {
    valid_did(&player.did)
        && !player.handle.eq_ignore_ascii_case("handle.invalid")
        && matches!(parse_input(&player.handle), Ok(InputType::Handle(parsed)) if parsed.eq_ignore_ascii_case(&player.handle))
}

pub(super) async fn search(
    State(server): State<Arc<Server>>,
    request: Request,
) -> Result<Json<Vec<Player>>, StatusCode> {
    static CAPACITY: Semaphore = Semaphore::const_new(8);
    server
        .browser_account(request.headers())
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let body = to_bytes(request.into_body(), 8192)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let search = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let _slot = CAPACITY.try_acquire().map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    timeout(Duration::from_secs(10), lookup(&server, search))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map(Json)
}

async fn lookup(server: &Server, request: Search) -> Result<Vec<Player>, StatusCode> {
    match request {
        Search::Resolve { query } if query.len() <= 512 => {
            let (did, handle, _) = server
                .client
                .resolve_player(&query)
                .await
                .map_err(|_| StatusCode::NOT_FOUND)?;
            Ok(vec![Player {
                did,
                handle: handle.unwrap_or_default(),
            }])
        }
        Search::Suggest { query } if valid_prefix(&query) => local(server, &query.to_ascii_lowercase(), &[]).await,
        Search::Labels { dids } if (1..=64).contains(&dids.len()) && dids.iter().all(|id| valid_did(id)) => {
            local(server, "", &dids).await
        }
        Search::Bluesky { query } if query.len() >= 3 && valid_prefix(&query) => bluesky(server, &query).await,
        _ => Err(StatusCode::BAD_REQUEST),
    }
}

async fn local(server: &Server, prefix: &str, dids: &[String]) -> Result<Vec<Player>, StatusCode> {
    let ((), projected) = tokio::join!(hosted::update(server, dids), projected(&server.pool, prefix, dids));
    let projected = projected.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(server.players.select(prefix, dids, projected))
}

async fn projected(pool: &PgPool, prefix: &str, dids: &[String]) -> Result<Vec<Player>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT a.did, a.handle FROM projection.accounts a
           WHERE a.active AND a.handle IS NOT NULL
             AND CASE WHEN cardinality($2::text[]) > 0 THEN a.did = ANY($2)
                      ELSE starts_with(lower(a.handle COLLATE "C"), $1) END
             AND EXISTS (SELECT 1 FROM projection.records r WHERE r.did = a.did
                 AND r.collection IN ('at.motet.pilot.profile','at.motet.pilot.character','at.motet.pilot.post')
                 AND r.cid IS NOT NULL AND r.record->>'$type' = r.collection
                 AND (r.collection <> 'at.motet.pilot.post' OR NOT EXISTS (
                     SELECT 1 FROM service.public_post_cutoff c
                     WHERE c.world = r.record->>'world' AND c.reads_restricted)))
           ORDER BY lower(a.handle COLLATE "C"), a.did COLLATE "C" LIMIT 64"#,
    )
    .bind(prefix)
    .bind(dids)
    .fetch_all(pool)
    .await
}

#[derive(Deserialize)]
struct Actors {
    actors: Vec<Player>,
}

async fn bluesky(server: &Server, query: &str) -> Result<Vec<Player>, StatusCode> {
    // An explicit choice, never the fallback for an empty local search. No
    // cookies, session or World information accompanies the public query.
    let url =
        format!("https://public.api.bsky.app/xrpc/app.bsky.actor.searchActorsTypeahead?q={query}&limit={SUGGESTIONS}");
    let bytes = server
        .pds
        .private_space_fetcher()
        .get_bytes(&url)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let Actors { actors } = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(actors.into_iter().take(SUGGESTIONS).filter(valid_hint).collect())
}
