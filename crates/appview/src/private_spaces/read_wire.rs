//! The controlled browser gets only the released presentation, never a repo reference.

use std::sync::Arc;

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_readmemberscene;
use motet_rules::world::Place;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use uuid::Uuid;

use super::continuation_wire;
use super::credential::{MAX_PLAY_SEQUENCE, ReaderError, SceneReadError, SceneRuntime};
use crate::api::State;
use crate::auth::{scene_continuation::SceneUse, session_cookie, store::SessionRef};

const READ: Method = Method {
    nsid: at_motet_pilot_readmemberscene::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 256,
};

pub(crate) fn register(service: Service<Arc<State>>, runtime: Arc<SceneRuntime>) -> Service<Arc<State>> {
    service.method(READ, move |state, caller, input| {
        let runtime = Arc::clone(&runtime);
        async move { read(&state, &runtime, &caller, input).await }
    })
}

pub(crate) fn is_method(method: &str) -> bool {
    method == READ.nsid
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    id: Uuid,
    #[serde(default, deserialize_with = "decode_after")]
    after: Option<Place>,
}

fn decode_after<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Place>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Cursor {
        epoch: u32,
        seq: u64,
    }

    let Cursor { epoch, seq } = Cursor::deserialize(deserializer)?;
    if seq > MAX_PLAY_SEQUENCE {
        return Err(serde::de::Error::custom("invalid place sequence"));
    }
    Ok(Some(Place { epoch, seq }))
}

async fn read(state: &State, runtime: &SceneRuntime, caller: &Caller, input: Input) -> Result<Response, XrpcError> {
    if !matches!(caller, Caller::AppviewSession { .. }) {
        return Err(XrpcError::AuthRequired);
    }
    if !input.params.is_empty() {
        return Err(invalid_read());
    }
    let input_body: ReadInput = serde_json::from_slice(&input.body).map_err(|_| invalid_read())?;
    let cookie = session_cookie(&input.headers)?;
    let session = SessionRef::from_cookie(cookie).ok_or(XrpcError::AuthRequired)?;
    let selection = state
        .auth
        .resolve_scene_continuation(&input.headers, input_body.id, SceneUse::Read)
        .await
        .map_err(|error| continuation_wire::error(&error))?;
    let client = state
        .client
        .roster_client(state.auth.pds())
        .map_err(|_| unavailable())?;
    let bytes = Box::pin(runtime.read_play(&client, &session, selection, input_body.after))
        .await
        .map_err(|error| read_error(&error))?;
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

fn invalid_read() -> XrpcError {
    XrpcError::InvalidRequest("Expected a read choice and an optional place cursor in the body.".into())
}

pub(crate) fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "Unavailable",
        message: "The member scene is temporarily unavailable.".into(),
    }
}

fn read_error(error: &SceneReadError) -> XrpcError {
    match error {
        SceneReadError::Reader(ReaderError::Session) => XrpcError::AuthRequired,
        SceneReadError::Reader(ReaderError::ConsentRequired) => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "ConsentRequired",
            message: "Scene read consent is required.".into(),
        },
        SceneReadError::Reader(ReaderError::NotFound) => XrpcError::NotFound,
        _ => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A cursor carries a position, not a document address; JSON rounding
    /// must never move a reader to a different position.
    #[test]
    fn read_input_never_accepts_an_external_target_or_lossy_cursor() {
        let id = Uuid::new_v4().to_string();
        let input: ReadInput = serde_json::from_value(json!({"id":id,"after":{"epoch":7,"seq":MAX_PLAY_SEQUENCE}}))
            .expect("last exact numeric position");
        assert_eq!(
            input.after,
            Some(Place {
                epoch: 7,
                seq: MAX_PLAY_SEQUENCE
            })
        );
        for invalid in [
            json!({"id":id,"scene":"forged"}),
            json!({"id":id,"after":{"epoch":7,"seq":8,"repo":"forged"}}),
            json!({"id":id,"after":{"epoch":7,"seq":MAX_PLAY_SEQUENCE + 1}}),
            json!({"id":id,"after":null}),
        ] {
            assert!(serde_json::from_value::<ReadInput>(invalid).is_err());
        }
    }
}
