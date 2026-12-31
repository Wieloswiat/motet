//! Browser-session World creation and public-scene procedures.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::{StreamExt as _, TryStreamExt as _, stream};
use motet_lexicons::at_motet_pilot_setscenecast::Placement;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::State;
use crate::auth::{pds::PdsError, store::SessionRef};
use crate::writes::client::{Client, ClientError, Target};

mod activity;
pub(crate) mod campaign;
pub(crate) mod character_review;
pub(crate) mod conversion;
mod creation;
mod creation_capability;
pub(crate) mod gm_roles;
pub(crate) mod legacy_history;
pub(crate) mod management;
pub(crate) mod member_activity;
pub(crate) mod member_characters;
pub(crate) mod member_edit;
pub(crate) mod member_table;
mod member_worlds;
pub(crate) mod members_scene;
pub(crate) mod membership;
pub(crate) mod release;
pub(crate) mod roster_consent;
pub(crate) mod scene_tools;
pub(crate) mod turns;
pub(crate) mod world_moderation;

const RESERVE_WORLD: &str = "at.motet.pilot.tenor.reserveWorld";
const CREATE_WORLD: &str = "at.motet.pilot.tenor.createWorld";
const OPEN_SCENE: &str = "at.motet.pilot.play.openScene";
const SET_CAST: &str = "at.motet.pilot.play.setSceneCast";
const CLOSE_SCENE: &str = "at.motet.pilot.play.closeScene";
const GET_CONTROLS: &str = "at.motet.pilot.play.getSceneControls";

const BEGIN: Method = Method {
    nsid: "at.motet.pilot.beginWorld",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 16 * 1024,
};
const FINISH: Method = Method {
    nsid: "at.motet.pilot.finishWorld",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 32 * 1024,
};
const OPEN: Method = Method {
    nsid: "at.motet.pilot.openScene",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 256 * 1024,
};

const CAST: Method = Method {
    nsid: "at.motet.pilot.setSceneCast",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 256 * 1024,
};
const CLOSE: Method = Method {
    nsid: "at.motet.pilot.closeScene",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

const CONTROLS: Method = Method {
    nsid: "at.motet.pilot.getSceneControls",
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};

/// Register World and scene procedures with the same browser-session boundary.
#[must_use]
pub fn register(service: Service<Arc<State>>, members_creation: bool) -> Service<Arc<State>> {
    let service = if members_creation {
        creation::register(service).method(members_scene::OPEN, members_scene::handle)
    } else {
        service
    };
    let service = turns::register(management::register(service));
    creation_capability::register(service)
        .method(activity::METHOD, activity::handle)
        .method(member_worlds::METHOD, member_worlds::handle)
        .method(BEGIN, begin_world)
        .method(FINISH, finish_world)
        .method(OPEN, open_scene)
        .method(CAST, set_scene_cast)
        .method(CLOSE, close_scene)
        .method(CONTROLS, get_scene_controls)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BeginInput {
    op: String,
    handle: String,
    name: String,
    visibility: Visibility,
    rotation_key: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Visibility {
    Public,
    Private,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Reserved {
    reservation: String,
    operation: Value,
    signing_bytes: String,
    expires_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Begun<'a> {
    #[serde(flatten)]
    reserved: Reserved,
    tenor: &'a str,
    tenor_url: &'a str,
}

async fn begin_world(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let session = delegated(&state, &caller, &input).await?;
    let request: BeginInput = serde_json::from_slice(&input.body).map_err(invalid)?;
    atproto_record::record_key::check_record_key(&request.op).map_err(invalid)?;
    if request.name.len() > 640 {
        return Err(invalid("World name exceeds 640 bytes"));
    }
    let target = state.client.default_target();
    // The browser offers no recovery-delegation choice. Do not silently give
    // the tenor a rotation key that could recover the owner's identity.
    let request = json!({
        "op": request.op,
        "handle": request.handle,
        "name": request.name,
        "visibility": request.visibility,
        "rotationKey": request.rotation_key,
        "tenorRotationKey": false,
    });
    let response = send_delegated(&state, &session, target, release::Access::Host, RESERVE_WORLD, &request).await?;
    let reserved: Reserved = serde_json::from_value(response).map_err(|_| upstream())?;
    if reserved.reservation.is_empty() || reserved.signing_bytes.is_empty() || !reserved.operation.is_object() {
        return Err(upstream());
    }
    Ok(Json(Begun {
        reserved,
        tenor_url: target.endpoint(),
        tenor: target.audience(),
    })
    .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FinishInput {
    reservation: String,
    signed_operation: Value,
}

#[derive(Deserialize, Serialize)]
struct Created {
    did: String,
    handle: String,
}

async fn finish_world(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let session = delegated(&state, &caller, &input).await?;
    let request: FinishInput = serde_json::from_slice(&input.body).map_err(invalid)?;
    let target = state.client.default_target();
    // The tenor remembers the reservation and signed genesis. Sending them
    // unchanged makes a caller's retry safe after an uncertain response.
    let request = json!({
        "reservation": request.reservation,
        "signedOperation": request.signed_operation,
    });
    let response = send_delegated(&state, &session, target, release::Access::Host, CREATE_WORLD, &request).await?;
    let created: Created = serde_json::from_value(response).map_err(|_| upstream())?;
    if created.did.is_empty() || created.handle.is_empty() {
        return Err(upstream());
    }
    Ok(Json(created).into_response())
}

// Tenor compares the whole request on retry. Do not add nulls to older operations.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpenInput {
    world: String,
    op: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arc: Option<String>,
    #[serde(default)]
    cast: Vec<String>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::character_choices",
        skip_serializing_if = "Option::is_none"
    )]
    characters: Option<Vec<String>>,
    #[serde(default, deserialize_with = "turn_days", skip_serializing_if = "Option::is_none")]
    turn_days: Option<i64>,
}

// Only omission selects Free. Never silently discard a malformed schedule.
fn turn_days<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    match i64::deserialize(deserializer)? {
        days @ (3 | 7 | 14) => Ok(Some(days)),
        _ => Err(serde::de::Error::custom("invalid turn length")),
    }
}

#[derive(Deserialize, Serialize)]
struct Opened {
    scene: String,
    uri: String,
    cid: String,
}

async fn open_scene(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let request = crate::writes::post::decode_input::<OpenInput>(&input, "invalid scene request");
    // Free scenes also support delegated clients. Authenticate them before
    // returning a decoding error, without ever delegating an ordered open.
    let ordered = if request.as_ref().is_ok_and(|r| r.turn_days.is_some()) {
        let Caller::AppviewSession { did, .. } = &caller else {
            return Err(XrpcError::AuthRequired);
        };
        Some(management::session(&state, &caller, &input, did).await?)
    } else {
        None
    };
    let session = match &ordered {
        Some(browser) => browser.delegation(),
        None => delegated(&state, &caller, &input).await?,
    };
    let mut request = request?;
    for key in std::iter::once(&request.op)
        .chain(&request.location)
        .chain(&request.arc)
    {
        atproto_record::record_key::check_record_key(key).map_err(|_| invalid("invalid scene request key"))?;
    }
    if request.title.len() > 1200 {
        return Err(invalid("scene title exceeds 1200 bytes"));
    }
    if request.cast.len() > 100 {
        return Err(invalid("cast exceeds 100 members"));
    }
    let target = state.client.world_target(&request.world).await.map_err(client_error)?;
    require_scene_support(
        &state,
        &session,
        &target,
        &request.world,
        request.turn_days,
        request.characters.as_deref(),
        None,
    )
    .await?;
    let response = if let Some(browser) = &ordered {
        request.cast = resolve_cast(&state.client, request.cast, CastOrder::AsGiven).await?;
        management::send_to_checked(
            &state,
            browser,
            &target,
            OPEN_SCENE,
            &request,
            release::Access::History(&request.world),
            || public_scene(&state, &request.world),
        )
        .await?
    } else {
        request.cast = resolve_cast(&state.client, request.cast, CastOrder::Canonical).await?;
        let body = serde_json::to_value(&request).map_err(|_| XrpcError::Internal)?;
        send_delegated(
            &state,
            &session,
            &target,
            release::Access::History(&request.world),
            OPEN_SCENE,
            &body,
        )
        .await?
    };
    let opened: Opened = serde_json::from_value(response).map_err(|_| upstream())?;
    if atproto_record::record_key::check_record_key(&opened.scene).is_err()
        || opened.uri != format!("at://{}/at.motet.pilot.scene/{}", request.world, opened.scene)
        || opened.cid.parse::<atproto_dasl::Cid>().is_err()
    {
        return Err(upstream());
    }
    Ok(Json(opened).into_response())
}

#[derive(Clone, Copy)]
enum CastOrder {
    Canonical,
    AsGiven,
}

impl CastOrder {
    fn normalize(self, cast: &mut Vec<String>) -> Result<(), XrpcError> {
        match self {
            // Legacy receipts compare the sorted set, even for cast edits.
            Self::Canonical => {
                cast.sort_unstable();
                cast.dedup();
            }
            Self::AsGiven => {
                let mut seen = BTreeSet::new();
                if !cast.iter().all(|did| seen.insert(did)) {
                    return Err(invalid("ordered cast contains the same player twice"));
                }
            }
        }
        Ok(())
    }
}

async fn resolve_cast(
    client: &crate::writes::client::Client,
    mut identifiers: Vec<String>,
    order: CastOrder,
) -> Result<Vec<String>, XrpcError> {
    order.normalize(&mut identifiers)?;
    // Lookup speed must not decide who goes first. A handle and a DID can
    // also name the same player, so check the resolved identities again.
    let mut cast = stream::iter(identifiers)
        .map(|identifier| async move { client.member_did(&identifier).await })
        .buffered(8)
        .try_collect()
        .await
        .map_err(client_error)?;
    order.normalize(&mut cast)?;
    Ok(cast)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneInput {
    world: String,
    scene: String,
    op: String,
    swap_record: String,
}

impl SceneInput {
    fn validate(&self) -> Result<(), XrpcError> {
        atproto_record::record_key::check_record_key(&self.op).map_err(invalid)?;
        atproto_record::record_key::check_record_key(&self.scene).map_err(invalid)?;
        self.swap_record.parse::<atproto_dasl::Cid>().map_err(invalid)?;
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CastInput {
    #[serde(flatten)]
    scene: SceneInput,
    cast: Vec<String>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::character_choices",
        skip_serializing_if = "Option::is_none"
    )]
    characters: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "motet_lexicons::scene_placement",
        skip_serializing_if = "Option::is_none"
    )]
    move_to: Option<Placement>,
}

async fn set_scene_cast(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let session = delegated(&state, &caller, &input).await?;
    let mut request: CastInput = crate::writes::post::decode_input(&input, "invalid cast change")?;
    request.scene.validate()?;
    if request.cast.len() > 100 {
        return Err(invalid("cast exceeds 100 members"));
    }
    let target = state
        .client
        .world_target(&request.scene.world)
        .await
        .map_err(client_error)?;
    require_scene_support(
        &state,
        &session,
        &target,
        &request.scene.world,
        None,
        request.characters.as_deref(),
        request.move_to.as_ref(),
    )
    .await?;
    request.cast = resolve_cast(&state.client, request.cast, CastOrder::Canonical).await?;
    let body = serde_json::to_value(&request).map_err(invalid)?;
    let reply = send_delegated(
        &state,
        &session,
        &target,
        release::Access::History(&request.scene.world),
        SET_CAST,
        &body,
    )
    .await?;
    changed_scene(&request.scene, reply)
}

async fn close_scene(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let session = delegated(&state, &caller, &input).await?;
    let request: SceneInput = serde_json::from_slice(&input.body).map_err(invalid)?;
    request.validate()?;
    let target = state.client.world_target(&request.world).await.map_err(client_error)?;
    let body = serde_json::to_value(&request).map_err(invalid)?;
    let reply = send_delegated(
        &state,
        &session,
        &target,
        release::Access::History(&request.world),
        CLOSE_SCENE,
        &body,
    )
    .await?;
    changed_scene(&request, reply)
}

// Spend a service token once. Neither a newer login for the same DID nor
// another account saved in this browser may authorize the reply.
async fn delegated<'a>(
    state: &State,
    caller: &'a Caller,
    input: &'a Input,
) -> Result<release::Delegation<'a>, XrpcError> {
    let (_, reference) = state.auth.delegated_session(caller, &input.headers).await?;
    Ok(release::Delegation {
        reference,
        actor: crate::auth::account_did(caller)?,
        browser: matches!(caller, Caller::AppviewSession { .. }).then_some(&input.headers),
    })
}

async fn checked_controls(
    state: &State,
    session: &release::Delegation<'_>,
    target: &Target,
    token: &str,
    world: &str,
) -> Result<Controls, XrpcError> {
    let check = || session.check(state, target, GET_CONTROLS, release::Access::History(world));
    check().await?;
    let controls = scene_controls(&state.client, target, token, world).await;
    check().await?;
    controls
}

async fn public_scene(state: &State, world: &str) -> Result<(), XrpcError> {
    if management::restricted(state, world).await? {
        return Err(XrpcError::NotFound);
    }
    Ok(())
}

async fn send_delegated(
    state: &State,
    session: &release::Delegation<'_>,
    target: &Target,
    access: release::Access<'_>,
    method: &str,
    body: &Value,
) -> Result<Value, XrpcError> {
    // Each attempt gets a fresh single-use token; the caller keeps its operation and swap unchanged.
    let token = state
        .auth
        .pds()
        .scoped_service_token_by_ref(&session.reference, target.audience(), method)
        .await
        .map_err(service_token_error)?;
    session.check(state, target, method, access).await?;
    let reply = state.client.post(target, &token, method, body).await;
    // A changed audience or grant cannot receive the earlier session's
    // receipt or a remote error. The World may have committed; keep the exact retry.
    session
        .check(state, target, method, access)
        .await
        .map_err(|_| upstream())?;
    reply.map_err(client_error)
}

fn changed_scene(request: &SceneInput, response: Value) -> Result<Response, XrpcError> {
    let changed: Opened = serde_json::from_value(response).map_err(|_| upstream())?;
    if request.scene != changed.scene
        || changed.uri != format!("at://{}/at.motet.pilot.scene/{}", request.world, changed.scene)
        || changed.cid.parse::<atproto_dasl::Cid>().is_err()
    {
        return Err(upstream());
    }
    Ok(Json(changed).into_response())
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Controls {
    set_cast: bool,
    close: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    character_cast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exact_public_edits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    move_scene: Option<bool>,
    // These capabilities are for AppView dispatch, not the public controls.
    #[serde(default, skip_serializing)]
    scene_tools: Option<bool>,
    #[serde(default, skip_serializing)]
    member_character_cast: Option<bool>,
    #[serde(default, skip_serializing)]
    member_ordered_turns: Option<bool>,
    #[serde(default, skip_serializing)]
    ordered_turns: bool,
}

async fn scene_controls(client: &Client, target: &Target, token: &str, world: &str) -> Result<Controls, XrpcError> {
    let response = client
        .query(target, token, GET_CONTROLS, &[("world", world)])
        .await
        .map_err(client_error)?;
    if !response.is_object() {
        return Err(upstream());
    }
    serde_json::from_value(response).map_err(|_| upstream())
}

async fn scoped_scene_controls(
    state: &State,
    session: &SessionRef,
    target: &Target,
    world: &str,
) -> Result<Controls, XrpcError> {
    let token = scoped_controls_token(state, session, target).await?;
    scene_controls(&state.client, target, &token, world).await
}

async fn scoped_controls_token(state: &State, session: &SessionRef, target: &Target) -> Result<String, XrpcError> {
    state
        .auth
        .pds()
        .scoped_service_token_by_ref(session, target.audience(), GET_CONTROLS)
        .await
        .map_err(service_token_error)
}

// A resumed outbox item must check the host that will receive this attempt.
pub(super) async fn require_edits(
    auth: &crate::auth::Server,
    client: &Client,
    session: &SessionRef,
    target: &Target,
    world: &str,
) -> Result<(), XrpcError> {
    let token = auth
        .pds()
        .scoped_service_token_by_ref(session, target.audience(), GET_CONTROLS)
        .await
        .map_err(service_token_error)?;
    if scene_controls(client, target, &token, world).await?.exact_public_edits != Some(true) {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "EditUnavailable",
            message: "This World does not support these post changes.".into(),
        });
    }
    Ok(())
}

// Older tenors silently ignore new fields. Check this target before every attempt.
async fn require_scene_support(
    state: &State,
    session: &release::Delegation<'_>,
    target: &Target,
    world: &str,
    turn_days: Option<i64>,
    characters: Option<&[String]>,
    move_to: Option<&Placement>,
) -> Result<(), XrpcError> {
    if turn_days.is_none() && characters.is_none() && move_to.is_none() {
        return Ok(());
    }
    let token = scoped_controls_token(state, &session.reference, target).await?;
    let controls = checked_controls(state, session, target, &token, world).await?;
    if turn_days.is_some() && !controls.ordered_turns {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "OrderedTurnsUnavailable",
            message: "This World does not support ordered turns.".into(),
        });
    }
    // Only the tenor can distinguish a new edit from an authorized retry
    // on an archived World. Check capability here, not the setCast hint.
    if move_to.is_some() && controls.move_scene != Some(true) {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "SceneMoveUnavailable",
            message: "This World does not support moving scenes.".into(),
        });
    }
    if characters.is_some() && controls.character_cast != Some(true) {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "CharacterCastUnavailable",
            message: "This World does not support casting characters.".into(),
        });
    }
    Ok(())
}

async fn get_scene_controls(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let session = delegated(&state, &caller, &input).await?;
    let [(name, world)] = input.params.as_slice() else {
        return Err(invalid("world is required and must be the only parameter"));
    };
    if name != "world" {
        return Err(invalid("world is required"));
    }
    let target = state.client.world_target(world).await.map_err(client_error)?;
    let token = state
        .auth
        .pds()
        .service_token_by_ref(&session.reference, target.audience(), GET_CONTROLS)
        .await
        .map_err(pds_error)?;
    let controls = checked_controls(&state, &session, &target, &token, world).await?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(controls),
    )
        .into_response())
}

fn invalid(error: impl std::fmt::Display) -> XrpcError {
    XrpcError::InvalidRequest(error.to_string())
}

fn forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "the signed-in member is not permitted to perform this operation".into(),
    }
}

pub(crate) fn upstream() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "the PDS or tenor could not complete the request".into(),
    }
}

// A refusal to mint the method token happens before contacting the World. A
// World refusing a valid token must not send a player through consent again.
fn service_token_error(error: PdsError) -> XrpcError {
    match error {
        PdsError::Status(StatusCode::FORBIDDEN) => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "OAuthSessionRequired",
            message: "Ask your account host to approve this action for Motet.".into(),
        },
        other => pds_error(other),
    }
}

fn pds_error(error: PdsError) -> XrpcError {
    match error {
        PdsError::Session => XrpcError::AuthRequired,
        PdsError::Status(StatusCode::FORBIDDEN) => forbidden(),
        other => {
            tracing::warn!(error = %other, "PDS write grant failed");
            upstream()
        }
    }
}

fn client_error(error: ClientError) -> XrpcError {
    match error {
        ClientError::NotFound => XrpcError::NotFound,
        ClientError::Forbidden => forbidden(),
        ClientError::TableNotSupported => XrpcError::Protocol {
            status: StatusCode::NOT_IMPLEMENTED,
            name: "NotSupported",
            message: "This World has a public profile and members-only scenes.".into(),
        },
        ClientError::InvalidRequest(message) => XrpcError::InvalidRequest(message),
        ClientError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "The World changed. Refresh before making another change.".into(),
        },
        ClientError::InvalidSwap => XrpcError::Protocol {
            status: StatusCode::BAD_REQUEST,
            name: "InvalidSwap",
            message: "the scene changed since the supplied swapRecord; reload before making a new change".into(),
        },
        ClientError::SceneClosed => XrpcError::Protocol {
            status: StatusCode::BAD_REQUEST,
            name: "SceneClosed",
            message: "the scene is already closed".into(),
        },
        ClientError::Unauthorized | ClientError::Upstream => {
            tracing::warn!(error = %error, "tenor request failed");
            upstream()
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// Sorting would change who goes first. Deduplicating aliases would
        /// silently change an ordered cast, but is required for old retries.
        #[test]
        fn only_legacy_casts_collapse_aliases_and_ignore_order(ids in proptest::collection::vec(0_u8..128, 0..=100)) {
            let input: Vec<_> = ids.iter().map(|id| format!("did:web:player{id}.test")).collect();
            let legacy: BTreeSet<_> = input.iter().collect();
            let mut cast = input.clone();
            let ordered = CastOrder::AsGiven.normalize(&mut cast);
            prop_assert_eq!(ordered.is_ok(), legacy.len() == input.len());
            if ordered.is_ok() {
                prop_assert_eq!(&cast, &input);
            }
            CastOrder::Canonical.normalize(&mut cast).unwrap();
            prop_assert!(cast.iter().eq(legacy));
        }
    }

    /// Silently dropping a malformed move could commit just the cast edit.
    /// Injecting an omitted axis could also change a retried operation.
    #[test]
    fn cast_edits_preserve_exact_placement_choices_or_reject_the_whole_change() {
        let mut wire = json!({
            "world":"did:web:world.test", "scene":"watch", "op":"move", "cast":[],
            "swapRecord":atproto_dasl::cid::compute_cid(b"scene").to_string()
        });
        let round_trip = |body: &Value| {
            let request = CastInput::deserialize(body).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), *body);
        };
        round_trip(&wire);
        for placement in [
            json!({"location":""}),
            json!({"arc":"story"}),
            json!({"location":"gate","arc":""}),
        ] {
            wire["moveTo"] = placement;
            round_trip(&wire);
        }
        wire["moveToo"] = json!({"location":"gate"});
        assert!(CastInput::deserialize(&wire).is_err());
        wire.as_object_mut().unwrap().remove("moveToo");
        for malformed in [
            Value::Null,
            json!({}),
            json!(["gate", "story"]),
            json!({"location":null, "arc":"story"}),
            json!({"arc":"", "place":"gate"}),
            json!({"location":"bad/key"}),
        ] {
            wire["moveTo"] = malformed;
            assert!(CastInput::deserialize(&wire).is_err());
        }
    }

    /// A new null field would change an earlier receipt. A malformed choice
    /// must never silently open a Free scene instead of the selected schedule.
    #[test]
    fn only_omitting_the_schedule_reuses_a_free_opening() {
        let mut wire = json!({"world":"did:web:world.test", "title":"Watch", "op":"first", "cast":[]});
        let request: OpenInput = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
        for invalid in [Value::Null, json!(5), json!("7")] {
            wire["turnDays"] = invalid;
            assert!(serde_json::from_value::<OpenInput>(wire.clone()).is_err());
        }
        wire["turnDays"] = json!(7);
        let request: OpenInput = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), wire);
    }
}
