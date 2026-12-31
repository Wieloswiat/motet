//! A scene choice is not a posting grant. Ask the World about the current
//! player and scene, never the projected cast or an earlier browser reply.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_play_scenetools::{self as host, SceneToolsInput, SceneToolsOutput};
use motet_lexicons::at_motet_pilot_scenetooldefs::{Card, Grant};
use motet_lexicons::at_motet_pilot_scenetools as browser;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgPool;

use super::{
    GET_CONTROLS, client_error, creation::no_store, forbidden, invalid, management, member_edit::reader_error,
    member_table::Choice, member_worlds, members_scene, release, scene_controls, service_token_error, turns, upstream,
};
use crate::api::State;
use crate::auth::{self, store::SessionRef};
use crate::outbox::cutoff;
use crate::writes::characters::Published;
use crate::writes::client::{Client, ClientError, Target};

#[cfg(test)]
mod tests;

const METHOD: Method = Method {
    nsid: browser::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_play).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    let form: browser::SceneToolsInput = turns::command(input, "invalid scene request")?;
    let session = management::session(state, caller, input, &form.actor).await?;
    let (world, scene, choice) = match (form.world, form.scene, form.id.as_deref()) {
        (Some(world), Some(scene), None) => (world, scene, None),
        (None, None, Some(id)) => {
            if !members_play {
                return Err(XrpcError::NotFound);
            }
            let choice = Choice::resolve(state, &session, id).await?;
            let space = choice.space()?;
            (space.space_did.clone(), space.space_key.as_str().into(), Some(choice))
        }
        _ => return Err(invalid("select one scene")),
    };
    let request = SceneToolsInput {
        actor: form.actor,
        world,
        scene,
        members_only: choice.is_some(),
        action: form.action,
        op: form.op,
        revision: form.revision,
        scene_cid: form.scene_cid,
        target: form.target,
        card: form.card,
        roll: form.roll,
        grant: form.grant,
        prompt: form.prompt,
        extra: form.extra,
    };
    if !request.valid(session.actor) {
        return Err(invalid("invalid scene request"));
    }
    let reply = if let Some(choice) = choice {
        let response = selected(state, &session, &request, &choice).await?;
        checked(&request, response)?
    } else {
        public(state, &session, &request).await?
    };
    Ok(Json(browser_reply(form.id, reply)?).into_response())
}

// Only public keys enter this query. The World supplies the approved version;
// the projection can hide it but can never substitute a newer one.
async fn visible_cards(
    pool: &PgPool,
    request: &SceneToolsInput,
    owner: &str,
    keys: &[&str],
) -> Result<BTreeMap<String, (String, String)>, XrpcError> {
    if request.members_only {
        return Err(XrpcError::NotFound);
    }
    let rows = sqlx::query_as::<_, Published>(include_str!("scene_tools/visible.sql"))
        .bind(&request.actor)
        .bind(&request.world)
        .bind(owner)
        .bind(keys)
        .fetch_all(pool)
        .await
        .map_err(|_| upstream())?;
    Ok(rows
        .into_iter()
        .filter_map(|row| row.card(owner).ok())
        .map(|card| (card.rkey, (card.cid, card.name)))
        .collect())
}

fn matches_pin(current: Option<&(String, String)>, cid: Option<&str>, name: &str) -> bool {
    current.is_some_and(|(pin, stored_name)| Some(pin.as_str()) == cid && stored_name == name)
}

async fn require_public_pin(
    pool: &PgPool,
    request: &SceneToolsInput,
    owner: &str,
    key: &str,
    cid: Option<&str>,
    name: &str,
) -> Result<(), XrpcError> {
    let pins = visible_cards(pool, request, owner, &[key]).await?;
    if matches_pin(pins.get(key), cid, name) {
        return Ok(());
    }
    Err(conflict())
}

async fn filter_public(
    pool: &PgPool,
    request: &SceneToolsInput,
    reply: &mut SceneToolsOutput,
) -> Result<(), XrpcError> {
    // Only the owner sees the directory. Everyone else sees at most their own grant.
    let (owner, keys) = if let Some(cards) = &reply.cards {
        (
            &reply.actor,
            cards.iter().map(|card| card.card.as_str()).collect::<Vec<_>>(),
        )
    } else if let Some(grant) = reply.grants.first() {
        (&grant.author, vec![grant.card.as_str()])
    } else {
        return Ok(());
    };
    let pins = visible_cards(pool, request, owner, &keys).await?;
    if let Some(cards) = &mut reply.cards {
        cards.retain(|c| matches_pin(pins.get(&c.card), c.cid.as_deref(), &c.name));
    }
    reply
        .grants
        .retain(|g| matches_pin(pins.get(&g.card), g.cid.as_deref(), &g.name));
    if request.grant.is_some() && !reply.grants.iter().any(|g| g.controller == request.actor) {
        return Err(conflict());
    }
    Ok(())
}

// Losing assignment permission removes the directory. A missing entry
// alone can mean the card’s PDS is down, not that the owner lost access.
fn assignment_card(reply: SceneToolsOutput, key: &str) -> Result<Card, XrpcError> {
    reply
        .cards
        .ok_or_else(forbidden)?
        .into_iter()
        .find(|c| c.card == key)
        .ok_or_else(conflict)
}

async fn public(
    state: &State,
    session: &management::BrowserSession<'_>,
    request: &SceneToolsInput,
) -> Result<SceneToolsOutput, XrpcError> {
    let target = state.client.world_target(&request.world).await.map_err(client_error)?;
    let open = || async {
        if cutoff::is_closed(&state.pool, &request.world)
            .await
            .map_err(|_| upstream())?
        {
            return Err(XrpcError::NotFound);
        }
        Ok(())
    };
    // Assignment carries a key, not a name or CID chosen by the browser. Pin
    // the approved version on this host before checking its public visibility.
    let card = if let Some(key) = &request.card {
        let current = status(&request.world, &request.scene, session.actor, false);
        let value = management::send_to_checked(
            state,
            session,
            &target,
            host::NSID,
            &current,
            release::Access::Open(&request.world),
            open,
        )
        .await?;
        Some(assignment_card(checked(&current, value)?, key)?)
    } else {
        None
    };
    let recheck = || async {
        if let Some(card) = &card {
            require_public_pin(
                &state.pool,
                request,
                session.actor,
                &card.card,
                card.cid.as_deref(),
                &card.name,
            )
            .await?;
        }
        open().await
    };
    let value = management::send_to_checked(
        state,
        session,
        &target,
        host::NSID,
        request,
        release::Access::Open(&request.world),
        recheck,
    )
    .await?;
    release_public(state, session, &target, request, checked(request, value)?).await
}

async fn release_public(
    state: &State,
    session: &management::BrowserSession<'_>,
    target: &Target,
    request: &SceneToolsInput,
    mut reply: SceneToolsOutput,
) -> Result<SceneToolsOutput, XrpcError> {
    if reply.grants.is_empty() && reply.cards.as_ref().is_none_or(Vec::is_empty) {
        return Ok(reply);
    }
    // Filtering can outlast the grant checked when the World replied. Even
    // if all cards disappear, the surviving roll requests are still private.
    let filtered = filter_public(&state.pool, request, &mut reply).await;
    session
        .delegation()
        .check(state, target, host::NSID, release::Access::Open(&request.world))
        .await
        .and(filtered)
        .map_err(|error| if request.op.is_some() { upstream() } else { error })?;
    Ok(reply)
}

async fn selected(
    state: &State,
    session: &management::BrowserSession<'_>,
    request: &SceneToolsInput,
    choice: &Choice,
) -> Result<Value, XrpcError> {
    let require_member = || member_worlds::require_private_session(state, session.headers, session.actor);
    require_member().await?;
    let target = members_scene::controlled_target(state, &request.world).await?;
    let client = state.client.roster_client(state.auth.pds()).map_err(|_| upstream())?;
    let reader = client
        .begin_selected_reader(&session.reference, choice.selection())
        .await
        .map_err(|error| reader_error(&error))?;
    // The Space generation, browser choice and RPC grant can change independently
    // while the World checks the player. Keep the original reader through release.
    let recheck = || async {
        reader.recheck_reader().await.map_err(|error| reader_error(&error))?;
        require_member().await?;
        choice.recheck(state, session, &request.world).await?;
        state
            .auth
            .check_browser_rpc(session.headers, session.actor, target.audience(), host::NSID)
            .await
    };
    management::send_to_checked(
        state,
        session,
        &target,
        host::NSID,
        request,
        release::Access::Members,
        recheck,
    )
    .await
}

fn checked(request: &SceneToolsInput, value: Value) -> Result<SceneToolsOutput, XrpcError> {
    let reply: SceneToolsOutput = turns::response_body(value)?;
    if !reply.matches(request) {
        return Err(upstream());
    }
    Ok(reply)
}

fn browser_reply(id: Option<String>, reply: SceneToolsOutput) -> Result<browser::SceneToolsOutput, XrpcError> {
    if reply.members_only != id.is_some() {
        return Err(upstream());
    }
    Ok(browser::SceneToolsOutput {
        actor: reply.actor,
        world: (!reply.members_only).then_some(reply.world),
        scene: (!reply.members_only).then_some(reply.scene),
        id,
        scene_cid: reply.scene_cid,
        revision: reply.revision,
        can_assign: reply.can_assign,
        can_ask: reply.can_ask,
        players: reply.players,
        cards: reply.cards,
        grants: reply.grants,
        prompts: reply.prompts,
        extra: reply.extra,
    })
}

fn status(world: &str, scene: &str, actor: &str, members_only: bool) -> SceneToolsInput {
    SceneToolsInput {
        actor: actor.into(),
        world: world.into(),
        scene: scene.into(),
        members_only,
        action: "status".into(),
        op: None,
        revision: None,
        scene_cid: None,
        target: None,
        card: None,
        roll: None,
        grant: None,
        prompt: None,
        extra: serde_json::Map::new(),
    }
}

fn conflict() -> XrpcError {
    client_error(ClientError::Conflict)
}

fn post_request(record: &Value, actor: &str, members_only: bool) -> Result<SceneToolsInput, XrpcError> {
    let world = record.get("world").and_then(Value::as_str).ok_or_else(conflict)?;
    let scene = record.get("scene").and_then(Value::as_str).ok_or_else(conflict)?;
    let mut request = status(world, scene, actor, members_only);
    // Correcting prose still requires permission to speak as the NPC, but
    // an admitted answer must not require or spend a second prompt.
    let editing = record.get("previousAdmission").is_some_and(Value::is_object);
    if editing && record.get("npc").is_none() {
        return Ok(request);
    }
    request.action = "check".into();
    if let Some(npc) = record.get("npc") {
        request.grant = Some(npc.get("grant").and_then(Value::as_str).ok_or_else(conflict)?.into());
    }
    if !editing && let Some(id) = record.get("rollPrompt") {
        request.prompt = Some(id.as_str().ok_or_else(conflict)?.into());
        let roll = record.get("roll").ok_or_else(conflict)?;
        request.roll = Some(Deserialize::deserialize(roll).map_err(|_| conflict())?);
    }
    Ok(request)
}

/// The caller checks the posting session and ordinary cast rules separately.
/// No prose, card name or unrelated roll goes in the permission request.
#[expect(
    clippy::too_many_arguments,
    reason = "Both posting paths pin the same session, account, host and audience without a browser State"
)]
pub(crate) async fn check(
    pool: &PgPool,
    auth: &auth::Server,
    client: &Client,
    session: &SessionRef,
    target: &Target,
    actor: &str,
    record: &Value,
    members_only: bool,
) -> Result<(), XrpcError> {
    let request = post_request(record, actor, members_only)?;
    require_support(auth, client, session, target, actor, members_only).await?;
    let reply = preflight(auth, client, session, target, &request).await?;
    if request.grant.is_some() {
        let npc = require_exact_npc(&reply, record)?;
        if !members_only {
            require_public_pin(pool, &request, &npc.author, &npc.card, npc.cid.as_deref(), &npc.name).await?;
            auth.check_delegated_rpc(session, actor, target.audience(), host::NSID)
                .await?;
        }
    }
    Ok(())
}

fn require_exact_npc<'a>(reply: &'a SceneToolsOutput, record: &Value) -> Result<&'a Grant, XrpcError> {
    let current = reply
        .grants
        .iter()
        .find(|g| g.controller == reply.actor)
        .ok_or_else(conflict)?;
    let exact = serde_json::to_value(current).map_err(|_| XrpcError::Internal)?;
    if record.get("npc") != Some(&exact) {
        return Err(conflict());
    }
    Ok(current)
}

/// A lost receipt may outlive the prompt, cast or open scene. Ask only
/// whether this host enforces NPC and prompt checks at admission.
pub(crate) async fn require_support(
    auth: &auth::Server,
    client: &Client,
    session: &SessionRef,
    target: &Target,
    actor: &str,
    members_only: bool,
) -> Result<(), XrpcError> {
    if members_only && target.endpoint() != client.default_target().endpoint() {
        return Err(XrpcError::NotFound);
    }
    let world = target
        .audience()
        .strip_suffix("#motet_tenor")
        .ok_or(XrpcError::NotFound)?;
    let token = auth
        .pds()
        .scoped_service_token_by_ref(session, target.audience(), GET_CONTROLS)
        .await
        .map_err(service_token_error)?;
    let recheck = || async {
        auth.check_delegated_rpc(session, actor, target.audience(), GET_CONTROLS)
            .await?;
        auth.check_delegated_rpc(session, actor, target.audience(), host::NSID)
            .await
    };
    recheck().await?;
    let controls = scene_controls(client, target, &token, world).await?;
    recheck().await?;
    if controls.scene_tools != Some(true) {
        return Err(conflict());
    }
    Ok(())
}

async fn preflight(
    auth: &auth::Server,
    client: &Client,
    session: &SessionRef,
    target: &Target,
    request: &SceneToolsInput,
) -> Result<SceneToolsOutput, XrpcError> {
    if !request.valid(&request.actor)
        || target.audience().strip_suffix("#motet_tenor") != Some(request.world.as_str())
        || request.members_only && target.endpoint() != client.default_target().endpoint()
    {
        return Err(conflict());
    }
    let token = auth
        .pds()
        .scoped_service_token_by_ref(session, target.audience(), host::NSID)
        .await
        .map_err(service_token_error)?;
    let body = serde_json::to_value(request).map_err(|_| XrpcError::Internal)?;
    let recheck = || auth.check_delegated_rpc(session, &request.actor, target.audience(), host::NSID);
    recheck().await?;
    let response = client
        .post(target, &token, host::NSID, &body)
        .await
        .map_err(|error| match error {
            ClientError::InvalidRequest(_) => conflict(),
            other => client_error(other),
        })?;
    recheck().await?;
    checked(request, response)
}
