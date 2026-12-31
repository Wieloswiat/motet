//! Ask the configured tenor, never a caller-selected host, about this session only.

use std::sync::Arc;

use atproto_identity::validation::{is_valid_did_method_plc, is_valid_handle};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_listmemberworlds::{ListMemberWorldsInput, ListMemberWorldsOutput, NSID};
use motet_lexicons::at_motet_pilot_play_listmemberworlds as tenor;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::{creation::no_store, forbidden, invalid, management, service_token_error, upstream};
use crate::api::State;
use crate::auth::private_consent::ConsentError;
use crate::writes::client::ClientError;

pub(super) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 1024,
};

pub(super) async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    Ok(no_store(list(&state, &caller, &input).await))
}

async fn list(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    let request: ListMemberWorldsInput =
        serde_json::from_slice(&input.body).map_err(|_| invalid("invalid directory request"))?;
    if !input.params.is_empty() || !request.extra.is_empty() || !valid_cursor(request.cursor.as_deref()) {
        return Err(invalid("invalid directory request"));
    }
    let session = management::session(state, caller, input, did).await?;
    let target = state.client.default_target();
    let token = state
        .auth
        .pds()
        .scoped_service_token_by_ref(&session.reference, target.audience(), tenor::NSID)
        .await
        .map_err(service_token_error)?;
    let body = serde_json::to_value(request).map_err(|_| XrpcError::Internal)?;
    let check = || {
        state
            .auth
            .check_browser_rpc(&input.headers, did, target.audience(), tenor::NSID)
    };
    check().await?;
    let reply = state
        .client
        .post(target, &token, tenor::NSID, &body)
        .await
        .map_err(|error| match error {
            ClientError::InvalidRequest(_) => invalid("invalid directory request"),
            ClientError::Unauthorized | ClientError::Forbidden => forbidden(),
            _ => upstream(),
        })?;
    let page = validated(reply, did)?;
    if page.worlds.iter().any(|world| world.members_only) {
        require_private_session(state, &input.headers, did).await?;
    }
    check().await?;
    Ok(Json(page).into_response())
}

pub(super) async fn require_private_session(
    state: &State,
    headers: &axum::http::HeaderMap,
    did: &str,
) -> Result<(), XrpcError> {
    state
        .auth
        .private_roster_session(headers, did)
        .await
        .map(|_| ())
        .map_err(|error| match error {
            ConsentError::Session => XrpcError::AuthRequired,
            ConsentError::Unsupported => forbidden(),
            ConsentError::Unavailable => upstream(),
        })
}

fn valid_cursor(cursor: Option<&str>) -> bool {
    cursor.is_none_or(|value| {
        (1..=256).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn valid_world(world: &tenor::World) -> bool {
    world.extra.is_empty()
        && is_valid_did_method_plc(&world.did)
        && matches!(world.status.as_str(), "owner" | "member" | "invited")
        && world
            .handle
            .as_deref()
            .is_none_or(|handle| is_valid_handle(handle).as_deref() == Some(handle))
        && world
            .display_name
            .as_ref()
            .is_none_or(|name| !name.trim().is_empty() && name.len() <= 640 && !name.chars().any(char::is_control))
}

fn validated(reply: serde_json::Value, actor: &str) -> Result<ListMemberWorldsOutput, XrpcError> {
    let page: tenor::ListMemberWorldsOutput = serde_json::from_value(reply).map_err(|_| upstream())?;
    // Reject extra fields rather than forwarding roster or scene data. Order is
    // part of the continuation contract and also rules out duplicate entries.
    if page.actor != actor
        || !page.extra.is_empty()
        || !valid_cursor(page.cursor.as_deref())
        || page.worlds.len() > 16
        || !page.worlds.iter().all(valid_world)
        || !page.worlds.iter().is_sorted_by(|left, right| left.did < right.did)
    {
        return Err(upstream());
    }
    Ok(ListMemberWorldsOutput {
        worlds: page.worlds,
        cursor: page.cursor,
        extra: page.extra,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A misrouted reply or a future tenor extension must not send another
    /// account's invitation, a roster or private scene details to this browser.
    #[test]
    fn member_worlds_never_forwards_a_cross_account_or_expanded_reply() {
        let owner = "did:web:owner.example";
        let page = json!({"actor":owner,"worlds":[{"did":"did:plc:ewvi7nxzyoun6zhxrhs64oiz", "handle":"w.example.test",
            "membersOnly":true, "status":"invited"}]});
        assert!(validated(page.clone(), owner).is_ok());
        assert!(validated(page.clone(), "did:web:other.example").is_err());
        let mut expanded = page.clone();
        expanded["members"] = json!([owner]);
        assert!(validated(expanded, owner).is_err());
        let mut expanded = page;
        expanded["worlds"][0]["scene"] = json!("hidden");
        assert!(validated(expanded, owner).is_err());
    }
}
