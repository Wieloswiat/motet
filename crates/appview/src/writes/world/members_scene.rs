//! Stage an immutable private open; the tenor decides and owns the receipt.

use std::sync::Arc;
use std::time::Instant;

use atproto_dasl::Cid;
use atproto_identity::resolve::{InputType, parse_input};
use atproto_record::tid::Tid;
use atproto_space::{RecordUri, SpaceUri};
use axum::Json;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_play_openmembersscene as tenor;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use crate::api::State;
use crate::auth::{private_consent::ConsentError, store::SessionRef};
use crate::private_spaces::credential::SceneSelection;
use crate::writes::client::{ClientError, Target};
use crate::writes::post::decode_input;

use self::store::{Binding, Draft, Journal};
use super::{CastOrder, forbidden, invalid, upstream};

mod store;
#[cfg(test)]
mod tests;

const MEMBERS_SCENE: &str = motet_lexicons::at_motet_pilot_space_membersscene::NSID;
const SCENE_COLLECTION: &str = "at.motet.pilot.scene";
const MAX_TITLE_BYTES: usize = 1200;
const MAX_TITLE_GRAPHEMES: usize = 120;
const MAX_CAST: usize = 99;

pub(super) const OPEN: Method = Method {
    nsid: motet_lexicons::at_motet_pilot_openmembersscene::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 16 * 1024,
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    Stage(Draft),
    Open { attempt: Uuid },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    scene: String,
    space: String,
    generation: String,
    uri: String,
    cid: String,
}

/// A validated reply from the configured tenor for the original live opener.
/// Its session and parsed target never cross the response's wire boundary.
pub(crate) struct ValidatedOpened {
    body: Opened,
    session: SessionRef,
    space: SpaceUri,
    generation: Tid,
    observed: Instant,
}

impl ValidatedOpened {
    pub(crate) fn selection_pin(&self) -> (SessionRef, &SpaceUri, Tid, Instant) {
        (self.session, &self.space, self.generation, self.observed)
    }

    pub(crate) fn into_parts(self) -> (impl Serialize, SceneSelection) {
        let selection = SceneSelection::from_open_receipt(&self);
        (self.body, selection)
    }
}

pub(super) async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let mut response = match perform(&state, &caller, &input).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

async fn session_binding<'a>(
    state: &'a State,
    caller: &'a Caller,
    headers: &HeaderMap,
) -> Result<Binding<'a>, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    if !crate::auth::matches_account(headers, did, true) {
        return Err(XrpcError::AuthRequired);
    }
    let (session, provider) = state
        .auth
        .private_post_binding(headers, did)
        .await
        .map_err(|error| consent_error(&error))?;
    Ok(Binding {
        actor: did,
        session,
        provider,
    })
}

fn journal(state: &State) -> Journal<'_> {
    Journal {
        pool: &state.pool,
        seal: state.auth.members_world_seal(),
    }
}

async fn perform(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let action: Action = decode_input(input, "invalid members-only scene action")?;
    match action {
        Action::Stage(draft) => {
            let binding = session_binding(state, caller, &input.headers).await?;
            let draft = validate_draft(draft)?;
            let target = controlled_target(state, &draft.world).await?;
            state
                .client
                .require_hosted_world(&target, &draft.world)
                .await
                .map_err(|error| authority_error(&error))?;
            check_appointment(state, &binding, &input.headers, &target, &draft.world, None).await?;
            let attempt = journal(state)
                .stage(&binding, draft, target.endpoint().into())
                .await
                .map_err(journal_error)?;
            session_binding(state, caller, &input.headers).await?;
            Ok(Json(json!({"attempt":attempt})).into_response())
        }
        Action::Open { attempt } => {
            let (wire, _selection) = open(state, caller, &input.headers, attempt).await?.into_parts();
            Ok(Json(wire).into_response())
        }
    }
}

fn validate_title(title: &str) -> Result<(), XrpcError> {
    if title.is_empty() || title.len() > MAX_TITLE_BYTES || title.graphemes(true).count() > MAX_TITLE_GRAPHEMES {
        return Err(invalid(
            "the scene title must contain 1 to 120 characters and at most 1200 bytes",
        ));
    }
    Ok(())
}

fn validate_draft(mut draft: Draft) -> Result<Draft, XrpcError> {
    if !matches!(parse_input(&draft.world), Ok(InputType::Plc(did)) if did == draft.world) {
        return Err(invalid("a canonical World DID is required"));
    }
    let title = draft.title.trim();
    validate_title(title)?;
    if title.len() != draft.title.len() {
        draft.title = title.into();
    }
    if draft
        .directory_label
        .as_deref()
        .is_some_and(|label| !motet_lexicons::valid_directory_label(label))
    {
        return Err(invalid(
            "a directory label must be 1 to 80 characters without controls or surrounding whitespace",
        ));
    }
    if draft.cast.len() > MAX_CAST
        || draft.cast.iter().any(
            |did| !matches!(parse_input(did), Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == *did),
        )
    {
        return Err(invalid("select at most 99 cast accounts using their DIDs"));
    }
    if !motet_lexicons::valid_member_selections(&draft.member_characters) {
        return Err(invalid(
            "select at most 100 distinct characters with their exact revisions",
        ));
    }
    // The tenor adds the opener. Keep the chosen order for turns, but
    // preserve the sorted set used by older receipts for free scenes.
    let order = if draft.turn_days.is_some() {
        CastOrder::AsGiven
    } else {
        CastOrder::Canonical
    };
    order.normalize(&mut draft.cast)?;
    Ok(draft)
}

pub(super) async fn controlled_target(state: &State, world: &str) -> Result<Target, XrpcError> {
    let target = state
        .client
        .world_target(world)
        .await
        .map_err(|error| authority_error(&error))?;
    if target.endpoint() != state.client.default_target().endpoint() {
        return Err(XrpcError::NotFound);
    }
    Ok(target)
}

#[derive(Serialize)]
struct OpenRequest<'a> {
    op: Uuid,
    #[serde(flatten)]
    draft: &'a Draft,
}

impl OpenRequest<'_> {
    // Older tenors can silently ignore turns or assignments. Plain scenes
    // still work with older grants that do not cover the controls query.
    async fn into_body(
        self,
        controls: impl Future<Output = Result<super::Controls, XrpcError>>,
    ) -> Result<Value, XrpcError> {
        // Older attempts checked only bytes. Never shorten a reviewed title on retry.
        validate_title(&self.draft.title)?;
        let assigned = !self.draft.member_characters.is_empty();
        let ordered = self.draft.turn_days.is_some();
        if assigned || ordered {
            let controls = controls.await.map_err(controls_error)?;
            if ordered && controls.member_ordered_turns != Some(true) {
                return Err(XrpcError::Protocol {
                    status: StatusCode::NOT_IMPLEMENTED,
                    name: "NotSupported",
                    message: "This World does not support members-only turns.".into(),
                });
            }
            if assigned && controls.member_character_cast != Some(true) {
                return Err(XrpcError::Protocol {
                    status: StatusCode::NOT_IMPLEMENTED,
                    name: "NotSupported",
                    message: "This World does not support casting members-only characters.".into(),
                });
            }
        }
        serde_json::to_value(self).map_err(|_| XrpcError::Internal)
    }
}

async fn check_appointment(
    state: &State,
    binding: &Binding<'_>,
    headers: &HeaderMap,
    target: &Target,
    world: &str,
    generation: Option<i64>,
) -> Result<(), XrpcError> {
    let token = state
        .auth
        .opening_overview_token(headers, binding.session, binding.actor, world, generation)
        .await
        .map_err(|error| consent_error(&error))?;
    if let Some(token) = token {
        let method = motet_lexicons::at_motet_pilot_play_memberoverview::NSID;
        let reply = state
            .client
            .post(target, &token, method, &json!({"world":world}))
            .await
            .map_err(|error| authority_error(&error))?;
        super::member_table::check_opening_duty(reply, world, binding.actor, generation.is_none())?;
    }
    Ok(())
}

/// Run one staged open under the authenticated caller and the original session.
pub(crate) async fn open(
    state: &State,
    caller: &Caller,
    headers: &HeaderMap,
    attempt: Uuid,
) -> Result<ValidatedOpened, XrpcError> {
    let binding = session_binding(state, caller, headers).await?;
    let journal = journal(state);
    let intent = journal.load(&binding, attempt).await.map_err(journal_error)?;
    let world = &intent.draft.world;
    let target = controlled_target(state, world).await?;
    if target.endpoint() != intent.endpoint {
        return Err(XrpcError::NotFound);
    }
    let token = state
        .auth
        .private_scene_open_token(headers, binding.session, binding.actor, world)
        .await
        .map_err(|error| consent_error(&error))?
        .ok_or_else(consent_required)?;
    let request = OpenRequest {
        op: attempt,
        draft: &intent.draft,
    }
    .into_body(async {
        // Keep the PDS and host calls off the opening future's stack. Plain
        // scenes never poll this block and need no extra allocation.
        Box::pin(super::scoped_scene_controls(state, &binding.session, &target, world)).await
    })
    .await?;
    let grant_generation = token.generation;
    let check = || check_appointment(state, &binding, headers, &target, world, Some(grant_generation));
    check().await?;
    journal
        .begin_dispatch(binding.session, attempt)
        .await
        .map_err(journal_error)?;
    let token = state
        .auth
        .release_scene_open_token(headers, binding.session, token)
        .await
        .map_err(|error| consent_error(&error))?
        .ok_or_else(consent_required)?;
    let response = state
        .client
        .post(&target, &token, tenor::NSID, &request)
        .await
        .map_err(|error| authority_error(&error))?;
    let observed = Instant::now();
    let opened: Opened = serde_json::from_value(response).map_err(|_| upstream())?;
    let (space, generation) = opened.validate(world)?;
    // The tenor may have committed the opening while the account or grant changed.
    // Withhold the receipt but leave the exact attempt available for a retry.
    check().await.map_err(|_| upstream())?;
    if !state
        .auth
        .scene_open_grant_current(headers, binding.session, grant_generation)
        .await
        .map_err(|_| upstream())?
    {
        return Err(upstream());
    }
    Ok(ValidatedOpened {
        body: opened,
        session: binding.session,
        space,
        generation,
        observed,
    })
}

pub(super) fn validated_space(
    world: &str,
    scene: &str,
    raw: &str,
    generation: &str,
) -> Result<(SpaceUri, Tid), XrpcError> {
    if !Tid::decode(scene).is_ok_and(|parsed| parsed.encode() == scene) {
        return Err(upstream());
    }
    let parsed = Tid::decode(generation).map_err(|_| upstream())?;
    let space: SpaceUri = raw.parse().map_err(|_| upstream())?;
    if parsed.encode() != generation
        || space.space_did != world
        || space.space_type.as_str() != MEMBERS_SCENE
        || space.space_key.as_str() != scene
        || space.to_string() != raw
    {
        return Err(upstream());
    }
    Ok((space, parsed))
}

impl Opened {
    fn validate(&self, world: &str) -> Result<(SpaceUri, Tid), XrpcError> {
        let (space, generation) = validated_space(world, &self.scene, &self.space, &self.generation)?;
        let uri = RecordUri::parse(&self.uri).map_err(|_| upstream())?;
        if uri.space != space
            || uri.author_did != world
            || uri.collection != SCENE_COLLECTION
            || uri.rkey != self.scene
            || uri.to_string() != self.uri
            || !self.cid.parse::<Cid>().is_ok_and(|cid| cid.to_string() == self.cid)
        {
            return Err(upstream());
        }
        Ok((space, generation))
    }
}

// A missing controls endpoint or a conflict on that query says nothing
// about the opening. The browser must retain the attempt for an exact retry.
fn controls_error(error: XrpcError) -> XrpcError {
    match error {
        XrpcError::AuthRequired
        | XrpcError::Protocol {
            name: "OAuthSessionRequired" | "Forbidden",
            ..
        } => error,
        _ => upstream(),
    }
}

fn consent_required() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "WorldSceneOpenConsentRequired",
        message: "Approve scene opening for this World with your account provider before trying again.".into(),
    }
}

fn consent_error(error: &ConsentError) -> XrpcError {
    match error {
        ConsentError::Session => XrpcError::AuthRequired,
        ConsentError::Unsupported => forbidden(),
        ConsentError::Unavailable => upstream(),
    }
}

fn authority_error(error: &ClientError) -> XrpcError {
    match error {
        ClientError::NotFound => XrpcError::NotFound,
        ClientError::Forbidden | ClientError::Unauthorized => forbidden(),
        ClientError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "The World rejected this scene opening. Check the cast and selected characters.".into(),
        },
        ClientError::InvalidRequest(_) => invalid("the World host refused the exact scene-opening request"),
        _ => upstream(),
    }
}

fn journal_error(error: store::Error) -> XrpcError {
    match error {
        store::Error::Unavailable => XrpcError::NotFound,
        store::Error::Quota => XrpcError::Protocol {
            status: StatusCode::TOO_MANY_REQUESTS,
            name: "WorldSceneOpenQuota",
            message: "This browser session has too many staged or previously sent scene openings.".into(),
        },
        store::Error::Size => invalid("the scene-opening request exceeds the secure draft size"),
        store::Error::Store => XrpcError::Internal,
    }
}
