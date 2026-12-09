//! A new owner session can look up an immutable receipt, never retry creation.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::api::State;
use crate::auth::private_consent::ReceiptLookup;

use super::store::Phase;
use super::{Browser, checked_created, commit_created, consent_required, invalid, journal_error, no_store};

pub(super) const RECOVER: Method = Method {
    nsid: "at.motet.pilot.recoverMembersWorld",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 1024,
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    Authorize { attempt: Uuid },
    Lookup { attempt: Uuid },
}

#[derive(Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Receipt {
    Submitted,
    Created {
        did: String,
        handle: String,
        scene_read: String,
    },
}

pub(super) async fn recover(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(recover_receipt(&state, &caller, &input).await))
}

async fn recover_receipt(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let action: Action = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid World recovery action"))?;
    let attempt = match action {
        Action::Authorize { attempt } | Action::Lookup { attempt } => attempt,
    };
    let browser = Browser::new(state, caller, &input.headers)?;
    let current = browser.current().await?;
    let store = browser.store();
    let row = store
        .load_for_recovery(attempt, &current)
        .await
        .map_err(journal_error)?;
    let Phase::Finishing { signed } = row.phase() else {
        return Err(XrpcError::NotFound);
    };
    let lookup = ReceiptLookup::from_finishing(
        current.session,
        attempt,
        current.owner,
        current.tenor,
        &signed.reservation,
        &signed.did,
        signed.fingerprint,
    )
    .ok_or(XrpcError::Internal)?;
    if matches!(action, Action::Authorize { .. }) {
        // Forward the OAuth response intact, including its host-only binding cookie.
        return state
            .auth
            .start_private_receipt_consent(&input.headers, lookup)
            .await
            .map_err(|_| unavailable());
    }

    let token = state
        .auth
        .private_receipt_token(&input.headers, &lookup)
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(consent_required)?;
    let request = json!({
        "reservation": signed.reservation,
        "did": signed.did,
        "signedFingerprint": URL_SAFE_NO_PAD.encode(signed.fingerprint),
    });
    let receipt = match state
        .client
        .members_creation_receipt(&token.into_bearer(), &request)
        .await
    {
        Ok(Some(reply)) => serde_json::from_value(reply).map_err(|_| unavailable())?,
        Ok(None) => {
            tracing::debug!("authority has no matching World creation receipt");
            return Err(unavailable());
        }
        Err(_) => {
            tracing::warn!("World creation receipt authority is unavailable");
            return Err(unavailable());
        }
    };
    // Do not release private receipt details to a cookie revoked during the lookup.
    browser.current().await?;
    let Receipt::Created {
        did,
        handle,
        scene_read,
    } = receipt
    else {
        return Err(submitted());
    };
    let created = checked_created(signed, did, handle, &scene_read).ok_or_else(unavailable)?;
    commit_created(&store, row, created).await
}

fn submitted() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "WorldCreationReceiptPending",
        message: "The World host has the original request but has not confirmed completion. Do not start a replacement World.".into(),
    }
}

fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "WorldCreationReceiptUnavailable",
        message: "We could not confirm what happened to the original request. A World may already exist; do not start a replacement.".into(),
    }
}
