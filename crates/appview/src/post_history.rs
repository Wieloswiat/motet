//! A post version must still belong to an admitted place. A reply is not
//! permission to look up an arbitrary pin in the archive.

use std::sync::Arc;

use axum::response::Response;
use motet_lexicons::at_motet_pilot_posthistory::{self, PostHistoryInput, PostHistoryOutput};
use motet_lexicons::at_motet_pilot_querydefs::{AdmittedPost, Place, StrongRef};
use motet_lexicons::com_atproto_repo_strongref::StrongRef as PostPin;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::{Map, Value};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::api::{State, database_error, invalid, scene_response, valid_did, valid_rkey};
use crate::auth;
use crate::writes::post::decode_input;

const READ: Method = Method {
    nsid: at_motet_pilot_posthistory::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 16_384,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(READ, read)
}

// A hidden step must stop the history walk without leaking a cursor.
macro_rules! visible_versions {
    () => {
        concat!(
            ", readable_versions AS NOT MATERIALIZED (SELECT * FROM projection.posts v WHERE true",
            include_str!("post_history/public_links.sql"),
            ") ",
            include_str!("post_history/visible.sql")
        )
    };
}

/// Resolve an exact current post for an edit, reply or image. Do not
/// substitute another placement or use a historical pin as a write target.
pub(crate) async fn visible<'e>(
    executor: impl PgExecutor<'e>,
    actor: &str,
    world: &str,
    scene: &str,
    post: &PostPin,
    admission: Option<&PostPin>,
) -> sqlx::Result<Option<Value>> {
    let candidate =
        sqlx::query_as::<_, Current>(concat!(include_str!("post_history/current.sql"), visible_versions!()))
            .bind(actor)
            .bind(world)
            .bind(scene)
            .bind(admission.map(|pin| &pin.uri))
            .bind(admission.map(|pin| &pin.cid))
            .bind(&post.uri)
            .bind(&post.cid)
            .fetch_optional(executor)
            .await?;
    Ok(candidate.filter(Current::verified).map(|row| row.record))
}

#[derive(sqlx::FromRow)]
struct Current {
    record: Value,
    author: String,
    npc_grant: Option<String>,
    roll_prompt: Option<String>,
    requested_by: Option<Value>,
    roll: Option<Value>,
}

impl Current {
    // Never republish an unverified claim as part of a correction. The
    // original admission, not a later assignment or roll, supplies the proof.
    fn verified(&self) -> bool {
        if self.record.get("npc").is_some() {
            let Some(grant) = crate::api::npc_grant(&self.record, &self.author, false) else {
                return false;
            };
            if self.npc_grant.as_ref() != Some(&grant.grant) {
                return false;
            }
        }
        self.record.get("rollPrompt").is_none()
            || crate::api::answered_roll(
                &self.record,
                self.roll_prompt.as_deref(),
                crate::api::public_roll(self.requested_by.as_ref(), self.roll.as_ref()).as_ref(),
            )
    }
}

#[derive(sqlx::FromRow)]
struct Version {
    uri: String,
    cid: String,
    post_uri: String,
    post_cid: String,
    author: String,
    epoch: i64,
    place_seq: i64,
    record: Value,
    more: bool,
    revision: Option<Uuid>,
    authors: Vec<String>,
    archive_seq: i64,
    projection_id: i64,
    read_epoch: i64,
}

impl From<Version> for PostHistoryOutput {
    fn from(version: Version) -> Self {
        let admission = StrongRef {
            uri: version.uri,
            cid: version.cid,
            extra: Map::new(),
        };
        Self {
            before: version.more.then(|| admission.clone()),
            post: AdmittedPost {
                admission,
                uri: version.post_uri,
                cid: version.post_cid,
                author: version.author,
                author_handle: None,
                author_name: None,
                character_name: None,
                npc_name: None,
                answered_roll: None,
                place: Place {
                    epoch: version.epoch,
                    seq: version.place_seq,
                    extra: Map::new(),
                },
                value: version.record,
                roll: None,
                extra: Map::new(),
            },
            extra: Map::new(),
        }
    }
}

async fn read(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    let form: PostHistoryInput = decode_input(&input, "invalid post history request")?;
    if form.actor != did || !auth::matches_account(&input.headers, &did, true) {
        return Err(XrpcError::AuthRequired);
    }
    if !form.extra.is_empty()
        || !valid_did(&form.world)
        || !valid_rkey(&form.scene)
        || !form.admission.extra.is_empty()
        || form.before.as_ref().is_some_and(|pin| !pin.extra.is_empty())
        || !(form.mode == "earlier" || (form.mode == "reply" && form.before.is_none()))
    {
        return Err(invalid("post history request"));
    }
    let version: Version = sqlx::query_as(concat!(include_str!("post_history/history.sql"), visible_versions!()))
        .bind(&did)
        .bind(&form.world)
        .bind(&form.scene)
        .bind(&form.admission.uri)
        .bind(&form.admission.cid)
        .bind(&form.mode)
        .bind(form.before.as_ref().map(|pin| &pin.uri))
        .bind(form.before.as_ref().map(|pin| &pin.cid))
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| database_error(&error))?
        .ok_or(XrpcError::NotFound)?;

    // Recheck after the walk, including any wait for a session switch. A
    // new archive batch can withdraw either end or insert a missing link.
    let (active, epoch, mut tx) = state.auth.lock_public_reader(&input.headers).await?;
    if active != did {
        return Err(XrpcError::AuthRequired);
    }
    // A linked version in a different World may have become private.
    if epoch != version.read_epoch {
        return Err(XrpcError::NotFound);
    }
    let unchanged: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM projection.meta WHERE archive_seq = $1 AND tableoid::bigint = $6) \
           AND NOT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $2 AND reads_restricted) \
           AND (SELECT revision FROM service.moderation_safety WHERE actor = $3) IS NOT DISTINCT FROM $4 \
           AND NOT EXISTS (SELECT FROM service.moderation_safety \
                           WHERE (actor = $2 OR actor = ANY($5)) AND $3 = ANY(blocked))",
    )
    .bind(version.archive_seq)
    .bind(&form.world)
    .bind(&did)
    .bind(version.revision)
    .bind(&version.authors)
    .bind(version.projection_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| database_error(&error))?;
    if !unchanged {
        return Err(XrpcError::NotFound);
    }
    let response = scene_response(PostHistoryOutput::from(version));
    tx.commit().await.map_err(|error| database_error(&error))?;
    Ok(response)
}
