//! The hosted member directory. It does not disclose World-wide policy or scene contents.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Request};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use motet_lexicons::{
    at_motet_pilot_getmemberscenes, at_motet_pilot_resumememberroster as roster, at_motet_pilot_startmembersceneconsent,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::credential::RosterError;
use super::{continuation_wire, read_wire};
use crate::api::State;
use crate::auth::{
    matches_account,
    private_consent::{ConsentError, Intent},
    store::SessionRef,
};
use crate::writes::members_post;

const READ: Method = Method {
    nsid: at_motet_pilot_getmemberscenes::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const CONSENT: Method = Method {
    nsid: at_motet_pilot_startmembersceneconsent::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 256,
};
const RESUME: Method = Method {
    nsid: roster::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 512,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service
        .method(READ, read)
        .method(CONSENT, consent)
        .method(RESUME, resume)
}

pub(crate) fn is_method(nsid: &str) -> bool {
    [READ.nsid, CONSENT.nsid, RESUME.nsid].contains(&nsid)
}

pub(crate) async fn no_store(path: Result<Path<String>, PathRejection>, request: Request, next: Next) -> Response {
    let method = path.ok().map(|Path(nsid)| nsid);
    let read = method.as_deref().is_some_and(read_wire::is_method);
    let private = read
        || method.as_deref().is_some_and(crate::inbox::is_method)
        || method.as_deref().is_some_and(crate::moderation::is_method)
        || matches!(
            method.as_deref(),
            Some(
                motet_lexicons::at_motet_pilot_membership::NSID
                    | motet_lexicons::at_motet_pilot_managecharacter::NSID
                    | motet_lexicons::at_motet_pilot_playernotes::NSID
                    | motet_lexicons::at_motet_pilot_worldmoderation::NSID
                    | motet_lexicons::at_motet_pilot_campaign::NSID
                    | motet_lexicons::at_motet_pilot_characterreview::NSID
                    | motet_lexicons::at_motet_pilot_scenetools::NSID
                    | motet_lexicons::at_motet_pilot_gmroles::NSID
                    | motet_lexicons::at_motet_pilot_memberactivity::NSID
                    | motet_lexicons::at_motet_pilot_memberhistory::NSID
                    | motet_lexicons::at_motet_pilot_rosterconsent::NSID
                    | motet_lexicons::at_motet_pilot_convertworld::NSID
                    | motet_lexicons::at_motet_pilot_membersceneedit::NSID
                    | motet_lexicons::at_motet_pilot_membercharacters::NSID
                    | motet_lexicons::at_motet_pilot_memberaway::NSID
                    | motet_lexicons::at_motet_pilot_memberlore::NSID
                    | motet_lexicons::at_motet_pilot_memberoverview::NSID
                    | motet_lexicons::at_motet_pilot_memberturn::NSID
                    | motet_lexicons::at_motet_pilot_away::NSID
                    | motet_lexicons::at_motet_pilot_sceneturn::NSID
                    | motet_lexicons::at_motet_pilot_listactivity::NSID
                    | motet_lexicons::at_motet_pilot_manageworld::NSID
                    | motet_lexicons::at_motet_pilot_deleteworld::NSID
                    | motet_lexicons::at_motet_pilot_editlore::NSID
                    | motet_lexicons::at_motet_pilot_applications::NSID
                    | motet_lexicons::at_motet_pilot_posthistory::NSID
                    | motet_lexicons::at_motet_pilot_getpostimage::NSID
                    | motet_lexicons::at_motet_pilot_editpost::NSID
                    | motet_lexicons::at_motet_pilot_themehistory::NSID
                    | motet_lexicons::at_motet_pilot_accountrecords::NSID
                    | motet_lexicons::at_motet_pilot_removeaccountrecord::NSID
                    | motet_lexicons::at_motet_pilot_savetheme::NSID
                    | motet_lexicons::at_motet_pilot_getprofile::NSID
                    | motet_lexicons::at_motet_pilot_updateprofile::NSID
            )
        )
        || method.as_deref() == Some(motet_lexicons::at_motet_pilot_listmemberworlds::NSID)
        || method
            .as_deref()
            .is_some_and(|nsid| is_method(nsid) || continuation_wire::is_method(nsid) || members_post::is_method(nsid));
    let mut response = next.run(request).await;
    if read
        && response
            .extensions()
            .get::<motet_xrpc::limits::LimitRefusal>()
            .is_some()
    {
        response = read_wire::unavailable().into_response();
    }
    if private {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    response
}

async fn session(state: &State, caller: Caller, headers: &HeaderMap) -> Result<SessionRef, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    state
        .auth
        .private_roster_session(headers, &did)
        .await
        .map_err(|error| consent_error(&error))
}

async fn read(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let viewer = session(&state, caller, &input.headers).await?;
    let [(key, world)] = input.params.as_slice() else {
        return Err(missing_world());
    };
    if key != "world" {
        return Err(missing_world());
    }
    let client = state
        .client
        .roster_client(state.auth.pds())
        .map_err(|_| unavailable())?;
    let result = client
        .member_scenes(&viewer, world)
        .await
        .map_err(|error| roster_error(&error))?;
    Ok(Json(result).into_response())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentInput {
    world: String,
}

async fn consent(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let viewer = session(&state, caller, &input.headers).await?;
    let ConsentInput { world } = serde_json::from_slice(&input.body).map_err(|_| missing_world())?;
    let intent = Intent::for_member_roster(viewer, &world).ok_or_else(missing_world)?;
    let client = state
        .client
        .roster_client(state.auth.pds())
        .map_err(|_| unavailable())?;
    client
        .check_roster_host(&world)
        .await
        .map_err(|error| roster_error(&error))?;
    state
        .auth
        .start_private_consent(&input.headers, intent)
        .await
        .map_err(|error| consent_error(&error))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ResumeInput {
    actor: String,
    attempt: uuid::Uuid,
}

async fn resume(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    let invalid = || XrpcError::InvalidRequest("expected an account and roster approval attempt".into());
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let ResumeInput { actor, attempt } = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if actor != did || !matches_account(&input.headers, &did, true) {
        return Err(XrpcError::AuthRequired);
    }
    let world = state
        .auth
        .resume_member_roster(&input.headers, &did, attempt)
        .await
        .map_err(|error| consent_error(&error))?
        .ok_or_else(|| roster_error(&RosterError::ConsentRequired))?;
    Ok(Json(roster::ResumeMemberRosterOutput {
        world,
        extra: serde_json::Map::new(),
    })
    .into_response())
}

fn consent_error(error: &ConsentError) -> XrpcError {
    match error {
        ConsentError::Unavailable => unavailable(),
        ConsentError::Session | ConsentError::Unsupported => XrpcError::AuthRequired,
    }
}

fn missing_world() -> XrpcError {
    XrpcError::InvalidRequest("expected one known World DID".into())
}

fn roster_error(error: &RosterError) -> XrpcError {
    match error {
        RosterError::ConsentRequired => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "ConsentRequired",
            message: "Roster read consent is required.".into(),
        },
        RosterError::Refused => XrpcError::NotFound,
        RosterError::Unavailable { .. } => unavailable(),
    }
}

pub(crate) fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "Unavailable",
        message: "The member directory is temporarily unavailable.".into(),
    }
}
