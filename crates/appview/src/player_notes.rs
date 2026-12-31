//! A player's own text, never a post or a World record. Only saving needs
//! an active World. Leaving a World cannot strand a player's notebook.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use motet_lexicons::at_motet_pilot_playernotes::{NSID, PlayerNotesOutput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::api::{State, scene_response, valid_did};
use crate::auth::store::{SessionRef, SessionStore};
use crate::world_details::with_worlds;
use crate::writes::post::decode_input;
use crate::writes::world::{management, member_table};

#[cfg(test)]
mod tests;

const MAX_BYTES: usize = 65_536;
const INVALID: &str = "Invalid notebook request.";
const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 400 * 1024,
};

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        perform(&state, &caller, &input, members_play).await
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    actor: String,
    world: String,
    action: String,
    #[serde(default, deserialize_with = "revision")]
    revision: Option<Uuid>,
    #[serde(default, deserialize_with = "present")]
    body: Option<String>,
    #[serde(default, deserialize_with = "present")]
    members_only: Option<bool>,
}

// A supplied field must belong to this action. Do not treat null as omission.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn revision<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Uuid>, D::Error> {
    let raw = String::deserialize(deserializer)?;
    Uuid::try_parse(&raw)
        .ok()
        .filter(|id| id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == raw.as_str())
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom(INVALID))
}

impl Request {
    fn parse(input: &Input) -> Result<Self, XrpcError> {
        let form: Self = decode_input(input, INVALID)?;
        let valid = match (form.action.as_str(), &form.revision, &form.body, form.members_only) {
            ("get", None, None, None) | ("delete", Some(_), None, None) => true,
            ("save", Some(_), Some(body), Some(_)) => body.len() <= MAX_BYTES && !body.trim().is_empty(),
            _ => false,
        };
        if !valid || !valid_did(&form.world) {
            return Err(XrpcError::InvalidRequest(INVALID.into()));
        }
        Ok(form)
    }
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    let form = Request::parse(input)?;
    let session = management::session(state, caller, input, &form.actor).await?;
    // Check the host before taking locks. The projection can lag an archive.
    if let Some(members_only) = form.members_only {
        let open = if members_only {
            members_play && Box::pin(member_table::open_for_notes(state, &session, &form.world)).await?
        } else {
            // Do not resolve an arbitrary or restricted World from a notebook request.
            public_world(&state.pool, &form.world).await?
                && state
                    .client
                    .public_world_open(&form.world)
                    .await
                    .map_err(|_| XrpcError::NotFound)?
        };
        if !open {
            return Err(XrpcError::NotFound);
        }
    }
    let tx = state
        .auth
        .lock_write_session(caller, &input.headers, session.reference)
        .await?;
    let reply = commit(tx, state.auth.members_world_seal(), session.reference, form).await?;
    Ok(scene_response(reply))
}

#[derive(Default, Deserialize, Serialize)]
struct Saved {
    revision: Uuid,
    body: Option<String>,
}

async fn commit(
    mut tx: Transaction<'_, Postgres>,
    store: &SessionStore,
    session: SessionRef,
    form: Request,
) -> Result<PlayerNotesOutput, XrpcError> {
    let key = store.notes_id(&form.actor, &form.world);
    let mut current = load(&mut tx, store, &key).await?;
    if form.members_only == Some(false) && !public_world(&mut *tx, &form.world).await? {
        return Err(XrpcError::NotFound);
    }
    if let Some(expected) = form.revision {
        if current.revision != expected || (form.body.is_none() && current.body.is_none()) {
            return Err(conflict());
        }
        let next = Saved {
            revision: Uuid::new_v4(),
            body: form.body,
        };
        let sealed = store.seal_notes(&key, &next).map_err(|_| XrpcError::Internal)?;
        // A missing row cannot be locked. Concurrent first saves must still
        // choose a single winner. Deletion never restores that first revision.
        let statement = if current.revision.is_nil() {
            "INSERT INTO service.player_notes (key_id, sealed) VALUES ($1, $2) ON CONFLICT (key_id) DO NOTHING"
        } else {
            "UPDATE service.player_notes SET sealed = $2 WHERE key_id = $1"
        };
        let result = sqlx::query(statement)
            .bind(key.as_slice())
            .bind(sealed)
            .execute(&mut *tx)
            .await
            .map_err(|_| XrpcError::Internal)?;
        if result.rows_affected() != 1 {
            return Err(conflict());
        }
        current.revision = next.revision;
        current.body = None;
    }
    // lock_write_session pins the browser binding. Expiry can still fall
    // during the wait for a competing save, including on another device.
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM service.oauth_sessions WHERE id = $1
          AND NOT revoked AND NOT refreshing AND expires_at > clock_timestamp())",
    )
    .bind(session.as_bytes())
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| XrpcError::Internal)?;
    if !live {
        return Err(XrpcError::AuthRequired);
    }
    tx.commit().await.map_err(|_| XrpcError::Internal)?;
    Ok(PlayerNotesOutput {
        actor: form.actor,
        world: form.world,
        action: form.action,
        revision: current.revision.to_string(),
        body: current.body,
        extra: serde_json::Map::new(),
    })
}

async fn load(conn: &mut PgConnection, store: &SessionStore, key: &[u8; 32]) -> Result<Saved, XrpcError> {
    let sealed = sqlx::query_scalar("SELECT sealed FROM service.player_notes WHERE key_id = $1 FOR UPDATE")
        .bind(key.as_slice())
        .fetch_optional(conn)
        .await
        .map_err(|_| XrpcError::Internal)?;
    sealed
        .map(|bytes| store.open_notes(key, bytes))
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| XrpcError::Internal)
}

async fn public_world<'e>(conn: impl sqlx::PgExecutor<'e>, world: &str) -> Result<bool, XrpcError> {
    // Fail closed while a new profile and its settings are arriving separately.
    sqlx::query_scalar(with_worlds!(
        "SELECT EXISTS (
            SELECT FROM worlds w
            LEFT JOIN projection.records c ON c.uri = 'at://' || w.did || '/at.motet.pilot.worldConfig/self'
            WHERE w.did = $1 AND NOT w.restricted AND btrim(w.display_name) <> ''
              AND (c.cid IS NULL OR (w.config IS NOT NULL AND NOT (w.config ? 'archived')))
              AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $1 AND started IS NOT NULL)
        )"
    ))
    .bind(world)
    .fetch_one(conn)
    .await
    .map_err(|_| XrpcError::Internal)
}

fn conflict() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "Conflict",
        message: "Your notebook changed. Load it and compare before trying again.".into(),
    }
}
