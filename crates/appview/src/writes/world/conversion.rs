//! Owner-only conversion of a hosted public World. Neither a browser retry
//! nor a tenor response alone may open the members-only history.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_convertworld::{ConvertWorldInput, ConvertWorldOutput, NSID};
use motet_lexicons::at_motet_pilot_play_convertworld as host;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;

use self::evidence::{Phase, Status};
use super::{client_error, creation::no_store, forbidden, management, members_scene, service_token_error, upstream};
use crate::api::State;
use crate::auth::private_consent::ConsentError;
use crate::outbox::cutoff::{self, CloseResult, StartedClosing};
use crate::writes::client::{ClientError, Target};

mod evidence;
mod history;
pub(super) use history::valid;
#[cfg(test)]
mod tests;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(METHOD, |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input).await))
    })
}

fn conflict() -> XrpcError {
    client_error(ClientError::Conflict)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    actor: String,
    op: String,
    revision: String,
}

#[derive(sqlx::FromRow)]
struct Gate {
    pending: Option<sqlx::types::Json<Attempt>>,
    started: Option<Value>,
}

impl Gate {
    async fn read(pool: &PgPool, world: &str) -> Result<Self, XrpcError> {
        sqlx::query_as(
            "SELECT g.pending_start AS pending, g.started FROM projection.worlds w
             LEFT JOIN service.public_post_cutoff g ON g.world = w.did
             WHERE w.did = $1 AND EXISTS (SELECT FROM projection.meta WHERE version = $2)",
        )
        .bind(world)
        .bind(crate::projection::PROJECTION_VERSION)
        .fetch_optional(pool)
        .await
        .map_err(|_| XrpcError::Internal)?
        .ok_or(XrpcError::NotFound)
    }

    fn check(&self, form: &ConvertWorldInput, current: &Status) -> Result<(), XrpcError> {
        if let Some(attempt) = self.pending.as_deref() {
            if attempt.actor != form.actor {
                return Err(forbidden());
            }
            if evidence::tid(&attempt.op).is_none() || !evidence::revision(&attempt.revision) {
                return Err(upstream());
            }
        }
        let Status::Started(receipt, _) = current else {
            return if self.started.is_some() {
                Err(upstream())
            } else {
                Ok(())
            };
        };
        if self
            .started
            .as_ref()
            .is_some_and(|started| started != &receipt.evidence())
            || self.pending.as_ref().is_some_and(|p| p.op != receipt.op)
        {
            return Err(upstream());
        }
        if form.action == "convert"
            && self
                .pending
                .as_ref()
                .is_none_or(|p| Some(&p.revision) != form.revision.as_ref())
        {
            return Err(conflict());
        }
        Ok(())
    }

    async fn status(self, pool: &PgPool, current: Status) -> Result<Progress, XrpcError> {
        let (receipt, phase) = match current {
            Status::Public(rev) => {
                if let Some(attempt) = self.pending
                    && attempt.revision == rev
                {
                    return Ok(Progress::Started("closing", attempt.0.op));
                }
                return Ok(Progress::Public(rev));
            }
            Status::Started(receipt, phase) => (receipt, phase),
        };
        let name = match phase {
            Phase::Closing => "closing",
            Phase::Frozen { .. } => "checking",
            Phase::MembersOnly { head } => {
                match history::completion(pool, &receipt, &head)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                {
                    Some(true) => "membersOnly",
                    _ => "checking",
                }
            }
        };
        Ok(Progress::Started(name, receipt.op))
    }

    // Read the pending operation *before* asking the owner-authorized tenor.
    // A different public meta revision makes the old CAS permanently stale.
    // Replace only that exact attempt, never a later tab's confirmation.
    async fn reserve(&self, owner: &Owner<'_>, rev: &str) -> Result<(), XrpcError> {
        let form = owner.form;
        let op = form.op.as_deref().ok_or_else(conflict)?;
        if self.started.is_some() || form.revision.as_deref().is_some_and(|value| value != rev) {
            return Err(conflict());
        }
        let allowed = match self.pending.as_deref() {
            None => form.action == "convert",
            Some(p) if p.actor != form.actor => false,
            Some(p) if p.op == op => p.revision == rev,
            Some(p) => form.action == "convert" && p.revision != rev,
        };
        if !allowed {
            return Err(conflict());
        }
        let pending = json!({"actor": form.actor, "op": op, "revision":rev});
        let mut tx = owner.state.pool.begin().await.map_err(|_| XrpcError::Internal)?;
        let result = sqlx::query(
            "INSERT INTO service.public_post_cutoff AS gate (world, pending_start) VALUES ($1, $2)
             ON CONFLICT (world) DO UPDATE SET pending_start = EXCLUDED.pending_start
             WHERE gate.started IS NULL AND gate.pending_start IS NOT DISTINCT FROM $3",
        )
        .bind(&form.world)
        .bind(pending)
        .bind(self.pending.as_ref())
        .execute(&mut *tx)
        .await
        .map_err(|_| XrpcError::Internal)?;
        if result.rows_affected() != 1 {
            return Err(conflict());
        }
        // Let sign-out overtake both history validation and the cutoff wait.
        // Once committed, even a lost Start reply must keep public sends stopped.
        let session = &owner.session;
        owner
            .state
            .auth
            .lock_rpc(
                &mut tx,
                session.reference,
                session.actor,
                Some(session.headers),
                owner.target.audience(),
                host::NSID,
            )
            .await?;
        tx.commit().await.map_err(|_| XrpcError::Internal)
    }
}

enum Action<'a> {
    Status,
    Start(&'a str),
    Finish(&'a StartedClosing, &'a str),
}

struct Owner<'a> {
    state: &'a State,
    session: management::BrowserSession<'a>,
    target: Target,
    form: &'a ConvertWorldInput,
}

impl Owner<'_> {
    async fn check(&self) -> Result<(), XrpcError> {
        let session = &self.session;
        let active = self
            .state
            .auth
            .private_roster_session(session.headers, session.actor)
            .await
            .map_err(|error| match error {
                ConsentError::Session => XrpcError::AuthRequired,
                ConsentError::Unsupported => forbidden(),
                ConsentError::Unavailable => upstream(),
            })?;
        if active != session.reference {
            return Err(XrpcError::AuthRequired);
        }
        self.state
            .auth
            .check_browser_rpc(session.headers, session.actor, self.target.audience(), host::NSID)
            .await
    }

    async fn call(&self, action: Action<'_>) -> Result<Status, XrpcError> {
        self.check().await?;
        let token = self
            .state
            .auth
            .pds()
            .scoped_service_token_by_ref(&self.session.reference, self.target.audience(), host::NSID)
            .await
            .map_err(service_token_error)?;
        let world = &self.form.world;
        let body = match action {
            Action::Status => json!({"action":"status", "world":world}),
            Action::Start(rev) => json!({"action":"start", "world":world, "op":self.form.op, "revision":rev}),
            Action::Finish(receipt, head) => {
                // The PDS can stall while a later projection replaces a pin.
                if history::completion(&self.state.pool, receipt, head)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                    .is_none()
                {
                    return Err(upstream());
                }
                json!({"action":"finish", "world":world, "op":receipt.op, "finalCid":head})
            }
        };
        self.check().await?;
        let reply = self
            .state
            .client
            .convert_world(&self.target, &token, &body)
            .await
            .map_err(|error| match error {
                ClientError::Unauthorized | ClientError::Forbidden => forbidden(),
                ClientError::NotFound => XrpcError::NotFound,
                ClientError::Conflict => conflict(),
                _ => upstream(),
            })?;
        self.check().await?;
        evidence::checked(reply, self.form)
    }

    async fn advance(&self, gate: Gate) -> Result<Progress, XrpcError> {
        let form = self.form;
        let pool = &self.state.pool;
        let current = self.call(Action::Status).await?;
        gate.check(form, &current)?;
        if matches!(current, Status::Public(_))
            && !history::ready(pool, &form.world)
                .await
                .map_err(|_| XrpcError::Internal)?
        {
            return Err(conflict());
        }
        if form.action == "status" {
            return gate.status(pool, current).await;
        }
        let started = if let Status::Public(rev) = current {
            gate.reserve(self, &rev).await?;
            let response = self.call(Action::Start(&rev)).await?;
            if matches!(response, Status::Started(_, Phase::MembersOnly { .. })) {
                return Err(upstream());
            }
            response
        } else {
            current
        };
        let Status::Started(receipt, phase) = started else {
            return Err(upstream());
        };
        if Some(&receipt.op) != form.op.as_ref()
            || cutoff::close(pool, &receipt).await.map_err(|_| XrpcError::Internal)? == CloseResult::Conflict
        {
            return Err(conflict());
        }
        let name = self.progress(&receipt, phase).await?;
        Ok(Progress::Started(name, receipt.op))
    }

    async fn progress(&self, receipt: &StartedClosing, phase: Phase) -> Result<&'static str, XrpcError> {
        let pool = &self.state.pool;
        let head = match phase {
            Phase::Closing => return Ok("closing"),
            Phase::Frozen { head, records } => {
                if !history::restrict(pool, receipt, &head, &records)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                {
                    return Ok("checking");
                }
                head
            }
            Phase::MembersOnly { head } => {
                match history::completion(pool, receipt, &head)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                {
                    Some(true) => return Ok("membersOnly"),
                    Some(false) => head,
                    None => return Ok("checking"),
                }
            }
        };
        let Status::Started(confirmed, Phase::MembersOnly { head: final_head }) =
            self.call(Action::Finish(receipt, &head)).await?
        else {
            return Err(upstream());
        };
        if confirmed.as_ref() != receipt || final_head != head {
            return Err(upstream());
        }
        if !history::confirm(pool, receipt, &head)
            .await
            .map_err(|_| XrpcError::Internal)?
        {
            return Ok("checking");
        }
        Ok("membersOnly")
    }
}

enum Progress {
    Public(String),
    Started(&'static str, String),
}

async fn perform(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    if !state.client.conversion_configured() || !state.auth.member_scene_continuation_enabled() {
        return Err(XrpcError::NotFound);
    }
    let form = evidence::command(input)?;
    let session = management::session(state, caller, input, &form.actor).await?;
    super::member_worlds::require_private_session(state, &input.headers, &form.actor).await?;
    let target = members_scene::controlled_target(state, &form.world).await?;
    let owner = Owner {
        state,
        session,
        target,
        form: &form,
    };
    owner.check().await?;
    let gate = Gate::read(&state.pool, &form.world).await?;
    let progress = owner.advance(gate).await?;
    owner.check().await?;
    let (phase, revision, op) = match progress {
        Progress::Public(rev) => ("public", Some(rev), None),
        Progress::Started(name, op) => (name, None, Some(op)),
    };
    Ok(Json(ConvertWorldOutput {
        actor: form.actor,
        world: form.world,
        phase: phase.into(),
        revision,
        op,
        extra: form.extra,
    })
    .into_response())
}
