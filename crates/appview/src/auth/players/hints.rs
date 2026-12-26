//! Sign-in hints come from public profiles, never browser accounts or private membership.

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::time::timeout;

use super::{Player, SUGGESTIONS, Server, valid_hint, valid_prefix};
use crate::auth::trusted_origin;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Motet,
    Bluesky,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prefix {
    source: Source,
    query: String,
}

#[derive(Deserialize, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(in crate::auth) struct Hint {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub(super) player: Player,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

impl Hint {
    fn checked(mut self) -> Option<Self> {
        if !valid_hint(&self.player) {
            return None;
        }
        self.display_name = self
            .display_name
            .filter(|name| name.len() <= 640 && !name.trim().is_empty() && !name.contains(char::is_control));
        Some(self)
    }
}

// Pasted invite, reset and mail codes and app passwords can look like handles.
// This limits directory searches, not explicit OAuth sign-in.
fn sensitive(query: &str) -> bool {
    use crate::admin::base32;

    (query.len() == 8 && query.bytes().all(|c| c.is_ascii_digit()))
        || query.strip_prefix("pds-").is_some_and(|s| base32(s, 10))
        || base32(query, 24)
        || query.split_once('-').is_some_and(|(a, b)| base32(a, 5) && base32(b, 5))
        || (query.len() == 19
            && query
                .split('-')
                .all(|part| part.len() == 4 && part.bytes().all(|c| c.is_ascii_alphanumeric())))
        || (query.starts_with("eyj") && query.contains('.'))
}

pub(in crate::auth) async fn sign_in_hints(
    State(server): State<Arc<Server>>,
    request: Request,
) -> Result<Json<Vec<Hint>>, StatusCode> {
    static LOCAL: Semaphore = Semaphore::const_new(4);
    static REMOTE: Semaphore = Semaphore::const_new(4);
    let (parts, body) = request.into_parts();
    if !trusted_origin(&parts.headers, &server.origin) {
        return Err(StatusCode::FORBIDDEN);
    }
    if parts.uri.query().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let mut types = parts.headers.get_all(header::CONTENT_TYPE).iter();
    if !types
        .next()
        .is_some_and(|t| t.as_bytes().eq_ignore_ascii_case(b"application/json"))
        || types.next().is_some()
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let bytes = to_bytes(body, 1024).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let Prefix { source, mut query } = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    query.make_ascii_lowercase();
    if !valid_prefix(&query) || !query.starts_with(|c: char| c.is_ascii_alphanumeric()) || sensitive(&query) {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Slow directory requests must not tie up local suggestions or OAuth starts.
    let test_handle = query
        .trim_end_matches('.')
        .rsplit_once('.')
        .is_some_and(|(_, domain)| domain == "test");
    let capacity = match source {
        Source::Motet => &LOCAL,
        Source::Bluesky if query.len() >= 3 && !test_handle => &REMOTE,
        Source::Bluesky => return Err(StatusCode::BAD_REQUEST),
    };
    let _slot = capacity.try_acquire().map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    timeout(Duration::from_secs(3), async {
        match source {
            Source::Motet => profiles(&server, &query).await,
            Source::Bluesky => bluesky(&server, &query).await,
        }
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map(Json)
}

async fn profiles(server: &Server, query: &str) -> Result<Vec<Hint>, StatusCode> {
    let rows = sqlx::query_as::<_, Hint>(
        r#"SELECT a.did, a.handle,
                  CASE WHEN jsonb_typeof(r.record->'displayName') = 'string'
                       THEN r.record->>'displayName' END AS display_name
           FROM projection.accounts a JOIN projection.records r USING (did)
           WHERE a.active AND a.handle IS NOT NULL AND a.handle <> 'handle.invalid'
             AND r.collection = 'at.motet.pilot.profile' AND r.rkey = 'self'
             AND r.cid IS NOT NULL AND r.record->>'$type' = r.collection AND NOT (r.record ? 'labels')
             AND (starts_with(lower(a.handle COLLATE "C"), $1)
                  OR starts_with(lower(r.record->>'displayName'), $1))
           ORDER BY lower(a.handle COLLATE "C") = $1 DESC, starts_with(lower(a.handle COLLATE "C"), $1) DESC,
                    lower(a.handle COLLATE "C"), a.did COLLATE "C" LIMIT $2"#,
    )
    .bind(query)
    .bind(i64::from(SUGGESTIONS))
    .fetch_all(&server.pool)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(rows.into_iter().filter_map(Hint::checked).collect())
}

#[derive(Deserialize)]
struct Actors {
    actors: Vec<Actor>,
}

#[derive(Deserialize)]
struct Actor {
    #[serde(flatten)]
    hint: Hint,
    #[serde(default)]
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Label {
    val: String,
}

fn public_actors(bytes: &[u8]) -> Result<Vec<Hint>, StatusCode> {
    let Actors { actors } = serde_json::from_slice(bytes).map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(actors
        .into_iter()
        .take(usize::from(SUGGESTIONS))
        .filter(|actor| !actor.labels.iter().any(|label| label.val.starts_with('!')))
        .filter_map(|actor| actor.hint.checked())
        .collect())
}

pub(super) async fn bluesky(server: &Server, query: &str) -> Result<Vec<Hint>, StatusCode> {
    // Only the validated handle prefix leaves Motet. Neither the browser's
    // cookies nor a World, invitation or return path accompany it.
    let url =
        format!("https://public.api.bsky.app/xrpc/app.bsky.actor.searchActorsTypeahead?q={query}&limit={SUGGESTIONS}");
    let bytes = server
        .pds
        .private_space_fetcher()
        .get_bytes(&url)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    public_actors(&bytes)
}
