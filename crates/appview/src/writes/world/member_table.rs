//! A World selector may come from the member directory or the selected scene.
//! It never chooses the host and never replaces an active player's authorization.

use std::sync::Arc;

use atproto_identity::validation::is_valid_did_method_plc;
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::{
    at_motet_pilot_memberlore as lore, at_motet_pilot_memberoverview as overview,
    at_motet_pilot_play_memberlore as book, at_motet_pilot_play_memberoverview as table,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::management::BrowserSession;
use super::{Visibility, invalid, management, member_worlds, members_scene, turns, upstream};
use crate::api::State;
use crate::auth::scene_continuation::SceneUse;
use crate::private_spaces::{continuation_wire, credential::SceneSelection};

const OVERVIEW: Method = Method {
    nsid: overview::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};
const LORE: Method = Method {
    nsid: lore::NSID,
    max_body: 256 * 1024,
    ..OVERVIEW
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(OVERVIEW, overview).method(LORE, lore)
}

pub(super) struct Choice {
    id: Uuid,
    selection: SceneSelection,
}

impl Choice {
    pub(super) async fn resolve(state: &State, session: &BrowserSession<'_>, id: &str) -> Result<Self, XrpcError> {
        let parsed = Uuid::try_parse(id).map_err(|_| invalid("invalid scene choice"))?;
        if parsed.is_nil() || parsed.to_string() != id {
            return Err(invalid("invalid scene choice"));
        }
        let selection = state
            .auth
            .begin_scene_use(session.headers, parsed, SceneUse::Read)
            .await
            .map_err(|error| continuation_wire::error(&error))?;
        let (owner, _, _) = selection.consent_target().ok_or(XrpcError::NotFound)?;
        if owner != session.reference {
            return Err(XrpcError::AuthRequired);
        }
        Ok(Self { id: parsed, selection })
    }

    pub(super) fn space(&self) -> Result<&atproto_space::SpaceUri, XrpcError> {
        self.selection
            .consent_target()
            .map(|(_, space, _)| space)
            .ok_or(XrpcError::NotFound)
    }
}

pub(super) async fn send(
    state: &State,
    session: &BrowserSession<'_>,
    world: &str,
    method: &str,
    request: &(impl Serialize + Sync),
    choice: Option<&Choice>,
) -> Result<Value, XrpcError> {
    if !is_valid_did_method_plc(world) {
        return Err(invalid("expected a hosted World"));
    }
    let require_member = || member_worlds::require_private_session(state, session.headers, session.actor);
    require_member().await?;
    let target = members_scene::controlled_target(state, world).await?;
    // The browser can cancel this choice while the provider or World is responding.
    let recheck = || async {
        require_member().await?;
        if let Some(choice) = choice {
            let current = state
                .auth
                .resolve_scene_continuation(session.headers, choice.id, SceneUse::Read)
                .await
                .map_err(|error| continuation_wire::error(&error))?;
            let pinned = choice.selection.consent_target().ok_or(XrpcError::NotFound)?;
            if pinned.1.space_did != world || current.consent_target() != Some(pinned) {
                return Err(XrpcError::NotFound);
            }
        }
        Ok(())
    };
    management::send_to_checked(state, session, &target, method, request, &Visibility::Private, recheck).await
}

async fn overview(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: overview::MemberOverviewInput = turns::command(&input, "invalid World selector")?;
    if !form.extra.is_empty() {
        return Err(invalid("select one World"));
    }
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let (world, choice) = match (form.world, form.id) {
        (Some(world), None) => (world, None),
        (None, Some(id)) => {
            let choice = Choice::resolve(&state, &session, &id).await?;
            (choice.space()?.space_did.clone(), Some(choice))
        }
        _ => return Err(invalid("select one World")),
    };
    let request = table::MemberOverviewInput {
        world,
        extra: form.extra,
    };
    let response = send(&state, &session, &request.world, table::NSID, &request, choice.as_ref()).await?;
    let reply = checked_overview(response, &request.world, &form.actor)?;
    Ok(Json(reply).into_response())
}

fn checked_overview(value: Value, world: &str, actor: &str) -> Result<overview::MemberOverviewOutput, XrpcError> {
    let reply: overview::MemberOverviewOutput = turns::response_body(value)?;
    if reply.actor != actor
        || reply.world != world
        || !reply.extra.is_empty()
        || !reply.details.readable()
        || reply.details.join_policy != "invite"
        || reply.details.config.as_ref().is_some_and(|c| {
            c.announcement.is_some()
                || c.arcs.is_some()
                || c.archived.is_some()
                || c.locations.is_some()
                || c.recruiting.is_some()
                || c.sheet_fields.is_some()
                || c.sheet_mappings.is_some()
        })
    {
        return Err(upstream());
    }
    Ok(reply)
}

async fn lore(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: lore::MemberLoreInput = turns::command(&input, "invalid Lore request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let request = book::MemberLoreInput {
        world: form.world,
        action: form.action,
        op: form.op,
        page: form.page,
        revision: form.revision,
        content: form.content,
        q: form.q,
        extra: form.extra,
    };
    if !request.valid() {
        return Err(invalid("invalid Lore request"));
    }
    let response = send(&state, &session, &request.world, book::NSID, &request, None).await?;
    let reply: lore::MemberLoreOutput = turns::response_body(response)?;
    if !reply.matches(&request, &form.actor) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A valid owner form from a misrouted upstream must not become a member's
    /// overview. Even an invite-only form can contain private recruiting fields.
    #[test]
    fn the_overview_cannot_forward_an_owner_form_or_another_players_table() {
        let world = "did:web:table.test";
        let actor = "did:web:member.test";
        let mut reply = json!({"actor":actor,"world":world,"owner":false,"archived":false,
            "details":{"displayName":"The watch","joinPolicy":"invite","config":{"rules":"Read first"}}});
        assert!(checked_overview(reply.clone(), world, actor).is_ok());
        assert!(checked_overview(reply.clone(), world, "did:web:elsewhere.test").is_err());
        assert!(checked_overview(reply.clone(), "did:web:elsewhere.test", actor).is_err());
        reply["details"]["config"]["recruiting"] = json!({"notice":"Not a player notice"});
        assert!(checked_overview(reply, world, actor).is_err());
    }
}
