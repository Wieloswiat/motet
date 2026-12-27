//! One draft per player and scene incarnation. Neither saving nor loading sends a post.

use axum::http::{HeaderMap, StatusCode};
use motet_xrpc::{Caller, XrpcError, server::Input};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::progress::check_choice;
use super::{ReaderError, SceneReadError};
use crate::auth::{
    Server, matches_account,
    scene_continuation::SceneUse,
    store::{SessionRef, SessionStore},
};
use crate::private_spaces::access::{PrivateResponse, SpaceGeneration};
use crate::private_spaces::read_wire::unavailable;
use crate::writes::post::decode_input;

pub(in crate::private_spaces) const MAX_BYTES: usize = 65_536;
const INVALID: &str = "Invalid scene draft request.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    actor: String,
    id: String,
    action: String,
    #[serde(default, deserialize_with = "present")]
    revision: Option<String>,
    #[serde(default, deserialize_with = "present")]
    body: Option<String>,
}

// Only omission means create. Never interpret an explicit null as a missing revision.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

fn uuid(raw: &str) -> Result<Uuid, XrpcError> {
    Uuid::parse_str(raw)
        .ok()
        .filter(|id| !id.is_nil() && id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == raw)
        .ok_or_else(|| XrpcError::InvalidRequest(INVALID.into()))
}

pub(in crate::private_spaces) struct Draft<'a> {
    pub id: Uuid,
    actor: &'a str,
    store: &'a SessionStore,
    action: Action,
}

enum Action {
    Get,
    Save { revision: Option<Uuid>, body: String },
    Delete(Uuid),
}

#[derive(Serialize, Deserialize)]
struct Saved {
    revision: Uuid,
    body: String,
}

#[derive(Serialize)]
struct Reply {
    id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

pub(in crate::private_spaces) struct DraftReply {
    pub(super) bytes: Vec<u8>,
    pub(super) change: Change,
}

pub(super) struct Change {
    id: Uuid,
    key: [u8; 32],
    grant_generation: i64,
    expected: Option<Uuid>,
    operation: Operation,
}

enum Operation {
    Get,
    Save(Vec<u8>),
    Delete,
}

impl<'a> Draft<'a> {
    pub(in crate::private_spaces) fn parse(
        actor: &'a str,
        input: &Input,
        store: &'a SessionStore,
    ) -> Result<Self, XrpcError> {
        let request: Request = decode_input(input, INVALID)?;
        if request.actor != actor || !matches_account(&input.headers, actor, true) {
            return Err(XrpcError::AuthRequired);
        }
        let id = uuid(&request.id)?;
        let revision = request.revision.as_deref().map(uuid).transpose()?;
        let action = match (request.action.as_str(), revision, request.body) {
            ("get", None, None) => Action::Get,
            ("save", revision, Some(body)) if body.len() <= MAX_BYTES && !body.trim().is_empty() => {
                Action::Save { revision, body }
            }
            ("delete", Some(revision), None) => Action::Delete(revision),
            _ => return Err(XrpcError::InvalidRequest(INVALID.into())),
        };
        Ok(Self {
            id,
            actor,
            store,
            action,
        })
    }

    // All three need a posting choice. An archive still permits recovery and removal.
    pub(super) fn usage(&self) -> SceneUse {
        match self.action {
            Action::Save { .. } => SceneUse::Post,
            Action::Get | Action::Delete(_) => SceneUse::Read,
        }
    }

    pub(super) async fn prepare(
        self,
        pool: &PgPool,
        session: &SessionRef,
        audience: &SpaceGeneration,
    ) -> Result<(PrivateResponse, Change), SceneReadError> {
        let key = self
            .store
            .draft_id(self.actor, &audience.space.space_ref(), audience.generation);
        let (grant_generation, sealed): (i64, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT generation,
                    CASE WHEN $3 THEN (SELECT sealed FROM service.members_scene_drafts WHERE key_id = $2) END
             FROM service.oauth_sessions WHERE id = $1 AND NOT revoked AND NOT refreshing
             AND expires_at > clock_timestamp()",
        )
        .bind(session.as_bytes())
        .bind(key.as_slice())
        .bind(matches!(self.action, Action::Get))
        .fetch_optional(pool)
        .await
        .map_err(|_| SceneReadError::Unavailable)?
        .ok_or(ReaderError::Session)?;
        let mut reply = Reply {
            id: self.id,
            revision: None,
            body: None,
        };
        let (expected, operation) = match self.action {
            Action::Get => {
                if let Some(bytes) = sealed {
                    let saved: Saved = self
                        .store
                        .open_draft(&key, bytes)
                        .map_err(|_| SceneReadError::Unavailable)?;
                    reply.revision = Some(saved.revision);
                    reply.body = Some(saved.body);
                }
                (reply.revision, Operation::Get)
            }
            Action::Save { revision, body } => {
                let saved = Saved {
                    revision: Uuid::new_v4(),
                    body,
                };
                reply.revision = Some(saved.revision);
                let bytes = self
                    .store
                    .seal_draft(&key, &saved)
                    .map_err(|_| SceneReadError::Unavailable)?;
                (revision, Operation::Save(bytes))
            }
            Action::Delete(revision) => (Some(revision), Operation::Delete),
        };
        let change = Change {
            id: self.id,
            key,
            grant_generation,
            expected,
            operation,
        };
        let bytes = serde_json::to_vec(&reply).map_err(|_| SceneReadError::Unavailable)?;
        Ok((PrivateResponse::new(audience.clone(), bytes), change))
    }
}

impl DraftReply {
    pub(in crate::private_spaces) async fn finish(
        self,
        auth: &Server,
        caller: &Caller,
        headers: &HeaderMap,
        session: SessionRef,
    ) -> Result<Vec<u8>, XrpcError> {
        let tx = auth.lock_write_session(caller, headers, session).await?;
        self.change.commit(tx, auth.members_world_seal(), session).await?;
        Ok(self.bytes)
    }
}

impl Change {
    async fn commit(
        &self,
        mut tx: Transaction<'_, Postgres>,
        store: &SessionStore,
        session: SessionRef,
    ) -> Result<(), XrpcError> {
        let matched = self.apply(&mut tx, store).await?;
        check_choice(&mut tx, session, self.id, self.grant_generation, SceneUse::Post).await?;
        if !matched {
            return Err(XrpcError::Protocol {
                status: StatusCode::CONFLICT,
                name: "Conflict",
                message: "The draft changed. Load it and compare before trying again.".into(),
            });
        }
        tx.commit().await.map_err(|_| unavailable())
    }

    async fn apply(&self, conn: &mut PgConnection, store: &SessionStore) -> Result<bool, XrpcError> {
        if let Operation::Save(bytes) = &self.operation
            && self.expected.is_none()
        {
            let inserted = sqlx::query(
                "INSERT INTO service.members_scene_drafts (key_id, sealed) VALUES ($1, $2)
                 ON CONFLICT (key_id) DO NOTHING",
            )
            .bind(self.key.as_slice())
            .bind(bytes)
            .execute(conn)
            .await
            .map_err(|_| unavailable())?;
            return Ok(inserted.rows_affected() == 1);
        }
        // Never hold a row lock across authority checks. Even a staged get must
        // still describe the live draft, not a version another device deleted.
        let previous =
            sqlx::query_scalar("SELECT sealed FROM service.members_scene_drafts WHERE key_id = $1 FOR UPDATE")
                .bind(self.key.as_slice())
                .fetch_optional(&mut *conn)
                .await
                .map_err(|_| unavailable())?;
        let current = previous
            .map(|bytes| store.open_draft::<Saved>(&self.key, bytes))
            .transpose()
            .map_err(|_| unavailable())?;
        if current.map(|saved| saved.revision) != self.expected {
            return Ok(false);
        }
        let query = match &self.operation {
            Operation::Get => return Ok(true),
            Operation::Save(bytes) => {
                sqlx::query("UPDATE service.members_scene_drafts SET sealed = $2 WHERE key_id = $1")
                    .bind(self.key.as_slice())
                    .bind(bytes)
            }
            Operation::Delete => {
                sqlx::query("DELETE FROM service.members_scene_drafts WHERE key_id = $1").bind(self.key.as_slice())
            }
        };
        Ok(query.execute(conn).await.map_err(|_| unavailable())?.rows_affected() == 1)
    }
}

#[cfg(test)]
#[path = "draft/tests.rs"]
mod tests;
