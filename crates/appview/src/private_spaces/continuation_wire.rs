//! Controlled RPCs for choosing a scene and approving its exact consent.

use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use motet_lexicons::{
    at_motet_pilot_getmemberscenecontinuation, at_motet_pilot_memberscenecontinuation,
    at_motet_pilot_openandselectmemberscene,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::credential::{RosterError, SoleScene};
use crate::api::State;
use crate::auth::scene_continuation::{ContinuationError, Phase, Posting, Purpose, Stamp};
use crate::writes::world::members_scene;

const STATUS: Method = Method {
    nsid: at_motet_pilot_getmemberscenecontinuation::NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};
const CHOICE: Method = Method {
    nsid: at_motet_pilot_memberscenecontinuation::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};
const OPEN: Method = Method {
    nsid: at_motet_pilot_openandselectmemberscene::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 1024,
};

pub(crate) fn register(service: Service<Arc<State>>, posting: Posting) -> Service<Arc<State>> {
    service
        .method(STATUS, move |state, _caller, input| async move {
            status(&state, &input, posting).await
        })
        .method(CHOICE, move |state, _caller, input| async move {
            choice(&state, input, posting).await
        })
        .method(OPEN, open)
}

pub(crate) fn is_method(method: &str) -> bool {
    [STATUS.nsid, CHOICE.nsid, OPEN.nsid].contains(&method)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    SelectRoster { world: String },
    SelectLabel { world: String, choice: String },
    Consent { id: Uuid, purpose: Purpose, status: Phase },
    Cancel { id: Uuid, purpose: Purpose, status: Phase },
    PreparePost { id: Uuid, purpose: Purpose, status: Phase },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Open {
    attempt: Uuid,
    #[serde(default, deserialize_with = "decode_continuation_id")]
    continuation_id: Option<Uuid>,
}

// A null recovery ID must not turn a retry into a fresh opening.
fn decode_continuation_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Uuid>, D::Error> {
    Uuid::deserialize(deserializer).map(Some)
}

async fn status(state: &State, input: &Input, posting: Posting) -> Result<Response, XrpcError> {
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let pending = state
        .auth
        .scene_continuation_status(&input.headers)
        .await
        .map_err(|cause| error(&cause))?;
    let result = if posting.available() {
        json!({"pending": pending, "postingAvailable": true})
    } else {
        json!({"pending": pending})
    };
    Ok(Json(result).into_response())
}

async fn choice(state: &State, input: Input, posting: Posting) -> Result<Response, XrpcError> {
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let action = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    let headers = &input.headers;
    match action {
        Action::SelectRoster { world } => select_roster(state, &input, &world, None).await,
        Action::SelectLabel { world, choice } => select_roster(state, &input, &world, Some(&choice)).await,
        Action::Consent { id, purpose, status } => {
            let started = state
                .auth
                .consent_scene_choice(headers, Stamp { id, purpose, status }, posting)
                .await
                .map_err(|cause| error(&cause))?;
            let body = if let Some(url) = started.authorize_url {
                json!({"pending": started.pending, "authorizeUrl": url})
            } else {
                json!({"pending": started.pending})
            };
            let mut response = Json(body).into_response();
            if let Some(cookie) = started.cookie {
                response.headers_mut().extend(cookie);
            }
            Ok(response)
        }
        Action::Cancel { id, purpose, status } => {
            state
                .auth
                .cancel_scene_continuation(headers, Stamp { id, purpose, status })
                .await
                .map_err(|cause| error(&cause))?;
            Ok(Json(json!({"pending":null})).into_response())
        }
        Action::PreparePost { id, purpose, status } => {
            let pending = state
                .auth
                .prepare_scene_post(headers, Stamp { id, purpose, status }, posting)
                .await
                .map_err(|cause| error(&cause))?;
            Ok(Json(json!({"pending":pending})).into_response())
        }
    }
}

async fn select_roster(state: &State, input: &Input, world: &str, choice: Option<&str>) -> Result<Response, XrpcError> {
    let viewer = state
        .auth
        .scene_continuation_session(&input.headers)
        .await
        .map_err(|cause| error(&cause))?;
    let client = state
        .client
        .roster_client(state.auth.pds())
        .map_err(|_| error(&ContinuationError::Unavailable))?;
    let result = client
        .select_directory_scene(&viewer, world, choice)
        .await
        .map_err(|cause| match cause {
            RosterError::ConsentRequired => error(&ContinuationError::ConsentRequired),
            RosterError::Refused => XrpcError::NotFound,
            RosterError::Unavailable { .. } => error(&ContinuationError::Unavailable),
        })?;
    let body = match result {
        SoleScene::Empty => json!({"directory":"empty"}),
        SoleScene::Multiple(choices) if choices.is_empty() => json!({"directory":"multiple"}),
        SoleScene::Multiple(choices) => json!({"directory":"multiple", "choices":choices}),
        SoleScene::Incomplete => json!({"directory":"incomplete"}),
        SoleScene::Selected(selection) => {
            let pending = state
                .auth
                .select_roster_scene(&input.headers, selection)
                .await
                .map_err(|cause| error(&cause))?;
            json!({"directory":"sole", "pending":pending})
        }
    };
    Ok(Json(body).into_response())
}

async fn open(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    if !input.params.is_empty() {
        return Err(invalid());
    }
    let Open {
        attempt,
        continuation_id,
    } = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    let headers = &input.headers;
    let opening = state
        .auth
        .claim_scene_open(headers, attempt, continuation_id)
        .await
        .map_err(|cause| error(&cause))?;
    let (_receipt, selection) = members_scene::open(&state, &caller, headers, attempt)
        .await?
        .into_parts();
    // The upstream receipt is conclusive even if the local bridge expired or lost its slot.
    let body = state
        .auth
        .attach_opened_scene(headers, opening, selection)
        .await
        .map_or_else(
            |_| json!({"opened":true, "continuation":"unavailable"}),
            |pending| json!({"opened":true, "continuation":"selected", "pending":pending}),
        );
    Ok(Json(body).into_response())
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid private scene continuation request".into())
}

pub(crate) fn error(cause: &ContinuationError) -> XrpcError {
    let (status, name) = match cause {
        ContinuationError::Session => return XrpcError::AuthRequired,
        ContinuationError::Gone => return XrpcError::NotFound,
        ContinuationError::Unsupported => (StatusCode::NOT_IMPLEMENTED, "NotSupported"),
        ContinuationError::ConsentRequired => (StatusCode::FORBIDDEN, "ConsentRequired"),
        ContinuationError::InUse => (StatusCode::CONFLICT, "ContinuationInUse"),
        ContinuationError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "Unavailable"),
    };
    XrpcError::Protocol {
        status,
        name,
        message: cause.to_string(),
    }
}

pub(crate) fn unavailable() -> XrpcError {
    error(&ContinuationError::Unavailable)
}
