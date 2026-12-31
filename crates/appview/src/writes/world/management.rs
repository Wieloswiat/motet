//! The caller selects a World, not a host. Forward only a validated command
//! under the active player's grant, then check the audience of the reply.

use std::sync::Arc;

use axum::Json;
use axum::http::HeaderMap;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_play_applications::{ApplicationsInput, ApplicationsOutput};
use motet_lexicons::at_motet_pilot_play_deleteworld::{DeleteWorldInput, DeleteWorldOutput};
use motet_lexicons::at_motet_pilot_play_manageworld::{ManageWorldInput, ManageWorldOutput};
use motet_lexicons::at_motet_pilot_worlddefs::Application;
use motet_lexicons::{
    at_motet_pilot_applications as applications, at_motet_pilot_deleteworld as deletion,
    at_motet_pilot_manageworld as management, at_motet_pilot_play_applications as review,
    at_motet_pilot_play_deleteworld as host, at_motet_pilot_play_manageworld as owner,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Serialize;
use serde_json::Value;

use super::{client_error, forbidden, invalid, release, service_token_error, upstream};
use crate::api::{State, valid_did};
use crate::auth::{self, store::SessionRef};
use crate::outbox::cutoff;
use crate::writes::client::{ClientError, Target};
use crate::writes::post::decode_input;

const MANAGEMENT: Method = Method {
    nsid: management::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 128 * 1024,
};
const APPLICATIONS: Method = Method {
    nsid: applications::NSID,
    max_body: 32 * 1024,
    ..MANAGEMENT
};

const DELETION: Method = Method {
    nsid: deletion::NSID,
    max_body: 4 * 1024,
    ..MANAGEMENT
};

pub(super) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service
        .method(MANAGEMENT, manage)
        .method(APPLICATIONS, apply)
        .method(DELETION, delete)
}

// A saved account keeps its session reference when the browser switches.
// Keep the original cookie and selected actor alongside it for each World call.
pub(crate) struct BrowserSession<'a> {
    pub(crate) reference: SessionRef,
    pub(super) headers: &'a HeaderMap,
    pub(super) actor: &'a str,
}

impl BrowserSession<'_> {
    pub(crate) fn delegation(&self) -> release::Delegation<'_> {
        release::Delegation {
            reference: self.reference,
            actor: self.actor,
            browser: Some(self.headers),
        }
    }

    async fn check(&self, state: &State, target: &Target, method: &str) -> Result<(), XrpcError> {
        state
            .auth
            .check_browser_rpc(self.headers, self.actor, target.audience(), method)
            .await
    }
}

pub(crate) async fn session<'a>(
    state: &State,
    caller: &'a Caller,
    input: &'a Input,
    actor: &str,
) -> Result<BrowserSession<'a>, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    if actor != did || !auth::matches_account(&input.headers, did, true) {
        return Err(forbidden());
    }
    let (_, reference) = state.auth.delegated_session(caller, &input.headers).await?;
    Ok(BrowserSession {
        reference,
        headers: &input.headers,
        actor: did,
    })
}

pub(crate) async fn send(
    state: &State,
    session: &BrowserSession<'_>,
    world: &str,
    method: &str,
    request: &(impl Serialize + Sync),
) -> Result<Value, XrpcError> {
    let target = state.client.world_target(world).await.map_err(client_error)?;
    let access = if method == host::NSID {
        release::Access::Host
    } else {
        release::Access::History(world)
    };
    send_to_checked(state, session, &target, method, request, access, || async { Ok(()) }).await
}

/// The World is public, not the reply. A visibility change can start
/// while either the PDS or the World is responding.
pub(super) async fn send_public(
    state: &State,
    session: &BrowserSession<'_>,
    world: &str,
    method: &str,
    request: &(impl Serialize + Sync),
) -> Result<Value, XrpcError> {
    let target = state.client.world_target(world).await.map_err(client_error)?;
    let check = || async {
        if cutoff::is_closed(&state.pool, world)
            .await
            .map_err(|_| XrpcError::Internal)?
        {
            return Err(XrpcError::NotFound);
        }
        Ok(())
    };
    send_to_checked(
        state,
        session,
        &target,
        method,
        request,
        release::Access::Open(world),
        check,
    )
    .await
}

/// Additional consent can change independently of the browser session and RPC grant.
pub(super) async fn send_to_checked<F: Future<Output = Result<(), XrpcError>> + Send>(
    state: &State,
    session: &BrowserSession<'_>,
    target: &Target,
    method: &str,
    request: &(impl Serialize + Sync),
    access: release::Access<'_>,
    recheck: impl Fn() -> F + Send + Sync,
) -> Result<Value, XrpcError> {
    let token = state
        .auth
        .pds()
        .scoped_service_token_by_ref(&session.reference, target.audience(), method)
        .await
        .map_err(service_token_error)?;
    let body = serde_json::to_value(request).map_err(|_| XrpcError::Internal)?;
    // Either the PDS or the World can be slow. A switch during the first
    // wait must prevent a write; one during the second must withhold answers.
    recheck().await?;
    session.check(state, target, method).await?;
    let result = state.client.post(target, &token, method, &body).await;
    let write = method == host::NSID || body.get("op").is_some();
    release_reply(access, result, write, || async {
        recheck().await?;
        if matches!(access, release::Access::Members) {
            session.check(state, target, method).await
        } else {
            session.delegation().check(state, target, method, access).await
        }
    })
    .await
}

async fn release_reply<F: Future<Output = Result<(), XrpcError>>>(
    access: release::Access<'_>,
    result: Result<Value, ClientError>,
    write: bool,
    recheck: impl FnOnce() -> F,
) -> Result<Value, XrpcError> {
    let reply = result.map_err(|error| match error {
        ClientError::Unauthorized if matches!(access, release::Access::Members) => forbidden(),
        // Never echo a remote validation message that may contain an answer.
        ClientError::InvalidRequest(_) => invalid("the World refused this request"),
        other => client_error(other),
    })?;
    // The World may have committed the operation. A preflight refusal here
    // would let the browser retry with a new ID and create a second copy.
    match recheck().await {
        Ok(()) => Ok(reply),
        Err(_) if write => Err(upstream()),
        Err(error) => Err(error),
    }
}

async fn manage(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: management::ManageWorldInput = decode_input(&input, "invalid World settings")?;
    let current_session = session(&state, &caller, &input, &form.actor).await?;
    let request = ManageWorldInput {
        world: form.world,
        action: form.action,
        op: form.op,
        revision: form.revision,
        details: form.details,
        extra: form.extra,
    };
    if !request.valid() {
        return Err(invalid("invalid World settings"));
    }
    let private = form.members_only == Some(true);
    if !private && restricted(&state, &request.world).await? {
        return Err(XrpcError::NotFound);
    }
    let (target, current) = Box::pin(current_settings(
        &state,
        &current_session,
        &input,
        &form.actor,
        &request.world,
    ))
    .await?;
    if (private && !current.members_only) || (!private && restricted(&state, &request.world).await?) {
        return Err(XrpcError::NotFound);
    }
    if request.action == "get" {
        if current.members_only {
            current_session.check(&state, &target, owner::NSID).await?;
        } else {
            current_session
                .delegation()
                .check(&state, &target, owner::NSID, release::Access::History(&request.world))
                .await?;
        }
        return Ok(Json(current).into_response());
    }
    let session = session(&state, &caller, &input, &form.actor).await?;
    let saved = settings(&state, &session, &target, &request, current.members_only).await?;
    if saved.members_only != current.members_only || saved.public != current.public {
        return Err(upstream());
    }
    Ok(Json(saved).into_response())
}

pub(super) async fn restricted(state: &State, world: &str) -> Result<bool, XrpcError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT FROM service.public_post_cutoff WHERE world = $1 AND reads_restricted)")
        .bind(world)
        .fetch_one(&state.pool)
        .await
        .map_err(|_| XrpcError::Internal)
}

pub(crate) async fn current_settings(
    state: &State,
    session: &BrowserSession<'_>,
    input: &Input,
    actor: &str,
    world: &str,
) -> Result<(Target, ManageWorldOutput), XrpcError> {
    let target = state.client.world_target(world).await.map_err(client_error)?;
    let read = ManageWorldInput {
        world: world.into(),
        action: "get".into(),
        revision: None,
        op: None,
        details: None,
        extra: serde_json::Map::new(),
    };
    // Never send an edit first and only then discover that this session
    // cannot manage a members-only World. The tenor checks visibility in
    // the revision under its write lock and recognizes completed retries.
    let private = restricted(state, world).await?;
    let current = settings(state, session, &target, &read, private).await?;
    if private && !current.members_only {
        return Err(upstream());
    }
    if current.members_only {
        if target.endpoint() != state.client.default_target().endpoint() {
            return Err(XrpcError::NotFound);
        }
        super::member_worlds::require_private_session(state, &input.headers, actor).await?;
    }
    Ok((target, current))
}

async fn settings(
    state: &State,
    session: &BrowserSession<'_>,
    target: &Target,
    request: &ManageWorldInput,
    private: bool,
) -> Result<ManageWorldOutput, XrpcError> {
    let check = || async {
        if private {
            if target.endpoint() != state.client.default_target().endpoint() {
                return Err(XrpcError::NotFound);
            }
            super::member_worlds::require_private_session(state, session.headers, session.actor).await
        } else if restricted(state, &request.world).await? {
            Err(XrpcError::NotFound)
        } else {
            Ok(())
        }
    };
    let access = if private {
        release::Access::Members
    } else {
        release::Access::History(&request.world)
    };
    let reply = send_to_checked(state, session, target, owner::NSID, request, access, check).await?;
    let settings: ManageWorldOutput = serde_json::from_value(reply).map_err(|_| upstream())?;
    if !matches_settings(request, &settings) {
        return Err(upstream());
    }
    Ok(settings)
}

fn matches_settings(request: &ManageWorldInput, settings: &ManageWorldOutput) -> bool {
    if !settings.extra.is_empty()
        || settings.world != request.world
        || !super::membership::valid_revision(&settings.revision)
        || !settings.details.readable()
        || (settings.members_only && settings.public)
        || (!settings.public && settings.details.join_policy != "invite")
    {
        return false;
    }
    let Some(requested) = &request.details else { return true };
    let saved = &settings.details;
    // On the first owner edit a legacy profile gets a matching empty configuration.
    requested.display_name == saved.display_name
        && requested.description == saved.description
        && requested.join_policy == saved.join_policy
        && match (&requested.config, &saved.config) {
            (Some(expected), Some(actual)) => expected == actual,
            (None, Some(actual)) => serde_json::to_value(actual).is_ok_and(|v| v == serde_json::json!({})),
            _ => false,
        }
}

/// The World's host decides who may delete it. Its account status, not this
/// reply, removes the World from public pages.
async fn delete(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: deletion::DeleteWorldInput = decode_input(&input, "invalid World deletion")?;
    let session = session(&state, &caller, &input, &form.actor).await?;
    if !form.extra.is_empty() || !valid_did(&form.world) {
        return Err(invalid("invalid World deletion"));
    }
    let request = DeleteWorldInput {
        world: form.world,
        extra: form.extra,
    };
    let reply = send(&state, &session, &request.world, host::NSID, &request).await?;
    let reply: DeleteWorldOutput = serde_json::from_value(reply).map_err(|_| upstream())?;
    if reply.world != request.world || !reply.extra.is_empty() {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

async fn apply(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: applications::ApplicationsInput = decode_input(&input, "invalid application request")?;
    let session = session(&state, &caller, &input, &form.actor).await?;
    let request = ApplicationsInput {
        world: form.world,
        action: form.action,
        op: form.op,
        revision: form.revision,
        review_revision: form.review_revision,
        version: form.version,
        member: form.member,
        answers: form.answers,
        keep_draft: form.keep_draft,
        note: form.note,
        cursor: form.cursor,
        extra: form.extra,
    };
    if !request.valid() {
        return Err(invalid("invalid application request"));
    }
    let response = send(&state, &session, &request.world, review::NSID, &request).await?;
    let reply: ApplicationsOutput = serde_json::from_value(response).map_err(|_| upstream())?;
    if !matches_application(&request, &form.actor, &reply) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

fn matches_application(request: &ApplicationsInput, actor: &str, reply: &ApplicationsOutput) -> bool {
    if request.world != reply.world
        || !reply.extra.is_empty()
        || !super::membership::valid_revision(&reply.revision)
        || (reply.member && reply.invited == Some(true))
        || !reply.valid_review(&request.action, actor)
        || !reply.details.readable()
        || reply.join_policy != reply.details.join_policy
        || (!reply.closed && (reply.join_policy == "invite" || reply.details.config.is_none()))
        || reply.remaining.is_some_and(|remaining| !(0..=100).contains(&remaining))
        || !reply.applications.iter().all(Application::valid)
    {
        return false;
    }
    let entries = &reply.applications;
    if request.action != "list" {
        // Even a replay may return no application if the roster superseded it.
        let subject = request.member.as_deref().unwrap_or(actor);
        return reply.cursor.is_none()
            && entries.len() <= 1
            && entries.first().is_none_or(|entry| entry.member == subject);
    }
    let mut previous = request.cursor.as_deref();
    for entry in entries {
        if !matches!(entry.status.as_str(), "pending" | "revise")
            || previous.is_some_and(|did| entry.member.as_str() <= did)
        {
            return false;
        }
        previous = Some(&entry.member);
    }
    entries.len() <= 10 && (reply.cursor.is_none() || (entries.len() == 10 && reply.cursor.as_deref() == previous))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A private host's refusal means access was denied. An outage or a
    /// switch after the host accepted a write must not imply it is safe to
    /// submit the same intent under a new operation key.
    #[tokio::test]
    async fn private_writes_distinguish_denial_from_uncertain_delivery() {
        let send =
            |result, access| release_reply(release::Access::Members, result, true, || std::future::ready(access));
        assert_eq!(send(Err(ClientError::Unauthorized), Ok(())).await, Err(forbidden()));
        assert_eq!(send(Err(ClientError::Upstream), Ok(())).await, Err(upstream()));
        assert_eq!(
            send(Ok(json!({"revision":"changed"})), Err(forbidden())).await,
            Err(upstream())
        );
    }

    /// A replayed decision can return a personal note to an owner but not to
    /// a delegate. A roster must never be bundled with a reviewer's result.
    #[test]
    fn delegated_replies_cannot_repeat_private_decisions_or_expose_other_reviewers() {
        let reviewer = "did:web:reviewer.test";
        let request: ApplicationsInput = serde_json::from_value(json!({
            "world":"did:web:game.test", "action":"decline", "member":"did:web:player.test",
            "op":"decision", "version":"3jzfcijpj2z2a"
        }))
        .unwrap();
        let mut reply: ApplicationsOutput = serde_json::from_value(json!({
            "world":"did:web:game.test", "revision":"current", "closed":true, "member":true,
            "reviewer":true, "reviewRevision":"a".repeat(43), "joinPolicy":"invite",
            "details":{"displayName":"The watch", "joinPolicy":"invite"}, "applications":[]
        }))
        .unwrap();
        assert!(matches_application(&request, reviewer, &reply));
        reply.reviewers = Some(Vec::new());
        assert!(!matches_application(&request, reviewer, &reply));
        reply.reviewers = None;
        reply.applications.push(
            serde_json::from_value(json!({
                "member":"did:web:player.test", "version":"3jzfcijpj2z2b", "revision":"old",
                "status":"declined", "updatedAt":"2026-01-02T03:04:05Z", "note":"Only for you"
            }))
            .unwrap(),
        );
        assert!(!matches_application(&request, reviewer, &reply));
        reply.reviewer = None;
        assert!(matches_application(&request, "did:web:owner.test", &reply));
    }

    /// The host might return the applicant's draft alongside the decision.
    /// Reject it even if the application itself names the expected player.
    #[test]
    fn a_draft_belongs_only_in_the_accepted_players_status() {
        let player = "did:web:player.test";
        let status: ApplicationsInput =
            serde_json::from_value(json!({"world":"did:web:game.test","action":"status"})).unwrap();
        let decision = serde_json::from_value(json!({
            "world":"did:web:game.test", "action":"accept", "member":player,
            "op":"approve", "version":"3jzfcijpj2z2a", "revision":"current"
        }))
        .unwrap();
        let mut reply: ApplicationsOutput = serde_json::from_value(json!({
            "world":"did:web:game.test","revision":"current","closed":true,"member":true,"joinPolicy":"invite",
            "details":{"displayName":"The watch","joinPolicy":"invite"}, "draft":{"name":"Tern"},
            "applications":[{"member":player,"version":"3jzfcijpj2z2b","revision":"old",
                "status":"accepted","updatedAt":"2026-01-02T03:04:05Z"}]
        }))
        .unwrap();
        assert!(matches_application(&status, player, &reply));
        assert!(!matches_application(&decision, "did:web:owner.test", &reply));
        reply.applications[0].status = "withdrawn".into();
        assert!(!matches_application(&status, player, &reply));
        reply.applications[0].status = "accepted".into();
        reply.draft = Some(
            serde_json::from_value(json!({"name":"Tern", "fields":[],
            "answers":[{"id":"pace","value":["Daily"]}]}))
            .unwrap(),
        );
        assert!(!matches_application(&status, player, &reply));
    }

    /// An owner-only list accidentally returned to a status request would
    /// disclose another player's application, even on a single-row page.
    #[test]
    fn personal_status_cannot_include_another_players_application() {
        let request = serde_json::from_value(json!({"world":"did:web:game.test","action":"status"})).unwrap();
        let reply = serde_json::from_value(json!({
            "world":"did:web:game.test","revision":"current","closed":false,"member":false,"joinPolicy":"open",
            "details":{"displayName":"The watch","joinPolicy":"open","config":{}},
            "applications":[{"member":"did:web:player.test","version":"3jzfcijpj2z2a","revision":"old",
                "status":"declined","updatedAt":"2026-01-02T03:04:05Z","note":"Only for you"}]
        }))
        .unwrap();
        assert!(matches_application(&request, "did:web:player.test", &reply));
        assert!(!matches_application(&request, "did:web:someone.test", &reply));
    }
}
