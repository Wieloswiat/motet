use std::collections::BTreeSet;

use axum::response::Response;
use motet_lexicons::at_motet_pilot_moderationsafety::{ModerationSafetyInput, ModerationSafetyOutput};
use motet_xrpc::XrpcError;
use motet_xrpc::server::Input;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{conflict, forbidden, invalid};
use crate::{api, auth};

#[derive(sqlx::FromRow)]
struct Filters {
    revision: Uuid,
    muted: Vec<String>,
    blocked: Vec<String>,
    words: Vec<String>,
    content: String,
    spoilers: String,
}

pub(super) fn parse(actor: &str, input: &Input) -> Result<ModerationSafetyInput, XrpcError> {
    let request: ModerationSafetyInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if actor != request.actor {
        return Err(forbidden());
    }
    Ok(request)
}

pub(super) async fn handle(conn: &mut PgConnection, actor: &str, input: &Input) -> Result<Response, XrpcError> {
    let request = parse(actor, input)?;
    let mut filters = sqlx::query_as(
        "SELECT revision, muted, blocked, words, content, spoilers FROM service.moderation_safety WHERE actor = $1",
    )
    .bind(actor)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|_| XrpcError::Internal)?
    .unwrap_or_else(|| Filters {
        revision: Uuid::nil(),
        muted: Vec::new(),
        blocked: Vec::new(),
        words: Vec::new(),
        content: "warn".into(),
        spoilers: "warn".into(),
    });
    let save = request.action != "get";
    filters.apply(request)?;
    if save {
        filters.persist(conn, actor).await?;
    }
    Ok(api::scene_response(ModerationSafetyOutput {
        revision: filters.revision.to_string(),
        muted: filters.muted,
        blocked: filters.blocked,
        words: filters.words,
        content: filters.content,
        spoilers: filters.spoilers,
        extra: serde_json::Map::new(),
    }))
}

impl Filters {
    fn apply(&mut self, request: ModerationSafetyInput) -> Result<(), XrpcError> {
        let save = request.action == "save";
        if !request.extra.is_empty()
            || (request.action != "get") != request.revision.is_some()
            || save != request.content.is_some()
            || save != request.spoilers.is_some()
            || save != request.words.is_some()
        {
            return Err(invalid());
        }
        if request.revision.is_some_and(|value| value != self.revision.to_string()) {
            return Err(conflict());
        }
        match (request.action.as_str(), request.subject) {
            ("get", None) => {}
            ("save", None) => {
                let content = request.content.ok_or_else(invalid)?;
                let spoilers = request.spoilers.ok_or_else(invalid)?;
                let words = request.words.ok_or_else(invalid)?;
                if !matches!(content.as_str(), "show" | "warn" | "hide")
                    || !matches!(spoilers.as_str(), "warn" | "hide")
                    || !valid_words(&words)
                {
                    return Err(invalid());
                }
                self.content = content;
                self.spoilers = spoilers;
                self.words = words;
            }
            (action, Some(did)) if did != request.actor && auth::valid_player_did(&did) => {
                let accounts = match action {
                    "mute" | "unmute" => &mut self.muted,
                    "block" | "unblock" => &mut self.blocked,
                    _ => return Err(invalid()),
                };
                if matches!(action, "unmute" | "unblock") {
                    accounts.retain(|account| *account != did);
                } else if !accounts.contains(&did) {
                    if accounts.len() >= 500 {
                        return Err(invalid());
                    }
                    accounts.push(did);
                }
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }

    async fn persist(&mut self, conn: &mut PgConnection, actor: &str) -> Result<(), XrpcError> {
        // Never upsert a stale edit. If another tab created or deleted the
        // row while this request was running, the player must load it again.
        let create = self.revision.is_nil();
        let query = if create {
            "INSERT INTO service.moderation_safety (actor, revision, muted, blocked, words, content, spoilers) \
             VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (actor) DO NOTHING"
        } else {
            "UPDATE service.moderation_safety SET revision=$2, muted=$3, blocked=$4, words=$5, content=$6, spoilers=$7 \
             WHERE actor=$1 AND revision=$8"
        };
        let revision = Uuid::now_v7();
        let mut write = sqlx::query(query)
            .bind(actor)
            .bind(revision)
            .bind(&self.muted)
            .bind(&self.blocked)
            .bind(&self.words)
            .bind(&self.content)
            .bind(&self.spoilers);
        if !create {
            write = write.bind(self.revision);
        }
        if write
            .execute(conn)
            .await
            .map_err(|_| XrpcError::Internal)?
            .rows_affected()
            != 1
        {
            return Err(conflict());
        }
        self.revision = revision;
        Ok(())
    }
}

fn valid_words(words: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    words.len() <= 100
        && words.iter().all(|word| {
            (1..=128).contains(&word.len())
                && word.trim() == word
                && !word.chars().any(char::is_control)
                && seen.insert(word.to_lowercase())
        })
}
