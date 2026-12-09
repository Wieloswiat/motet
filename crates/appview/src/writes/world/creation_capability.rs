//! Read-only browser discovery of the controlled World creation flow.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_getmembersworldcreationcapability::{GetMembersWorldCreationCapabilityOutput, NSID};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::creation::no_store;
use crate::api::State;
use crate::auth::private_consent::ConsentError;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Query,
    access: Access::AppviewSession,
    max_body: 0,
};

pub(super) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(METHOD, capability)
}

async fn capability(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(
        async {
            if !input.params.is_empty() {
                return Err(XrpcError::InvalidRequest("unexpected capability parameter".into()));
            }
            let Caller::AppviewSession { did, .. } = caller else {
                return Err(XrpcError::AuthRequired);
            };
            let available = state
                .auth
                .private_creation_capability(&input.headers, &did)
                .await
                .map_err(|error| match error {
                    ConsentError::Session => XrpcError::AuthRequired,
                    ConsentError::Unsupported | ConsentError::Unavailable => XrpcError::Internal,
                })?;
            Ok(Json(GetMembersWorldCreationCapabilityOutput {
                available,
                extra: serde_json::Map::new(),
            })
            .into_response())
        }
        .await,
    ))
}
