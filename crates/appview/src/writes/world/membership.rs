//! The World decides roster changes. The AppView pins the expected browser account
//! and forwards only the fields for this action under a fresh World service token.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_membership::{MembershipInput, NSID};
use motet_lexicons::at_motet_pilot_play_membership as tenor;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::{
    client_error, creation::no_store, forbidden, invalid, management, member_table, release, service_token_error,
    upstream,
};
use crate::api::State;
use crate::auth;
use crate::outbox::cutoff;
use crate::writes::client::ClientError;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};

fn member_key(did: &str) -> bool {
    atproto_lexicon::validation::syntax::validate_did(did).is_ok()
        && atproto_record::record_key::is_valid_record_key(did)
}

pub(super) fn valid_revision(value: &str) -> bool {
    (1..=512).contains(&value.len()) && !value.chars().any(char::is_control)
}

fn command(input: MembershipInput, actor: &str) -> Result<tenor::MembershipInput, XrpcError> {
    if input.actor != actor {
        return Err(forbidden());
    }
    let (target, version) = match input.action.as_str() {
        "status" => (false, false),
        "invite" => (true, false),
        "cancel" | "remove" => (true, true),
        "accept" | "decline" | "leave" => (false, true),
        _ => return Err(invalid("unknown membership action")),
    };
    if !input.extra.is_empty()
        || input.member.is_some() != target
        || input.member.as_deref().is_some_and(|did| !member_key(did))
        || input.revision.is_some() != version
        || input.revision.as_deref().is_some_and(|rev| !valid_revision(rev))
        || input.op.is_some() != (input.action != "status")
        || input
            .op
            .as_deref()
            .is_some_and(|op| !atproto_record::record_key::is_valid_record_key(op))
    {
        return Err(invalid("invalid membership request"));
    }
    Ok(tenor::MembershipInput {
        world: input.world,
        members_only: input.members_only,
        action: input.action,
        member: input.member,
        revision: input.revision,
        op: input.op,
        extra: input.extra,
    })
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    member: String,
    revision: String,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "status",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Relationship {
    Owner {
        #[serde(skip_serializing_if = "Option::is_none")]
        members_only: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        invitations: Vec<Entry>,
        members: Vec<Entry>,
    },
    Invited {
        #[serde(skip_serializing_if = "Option::is_none")]
        members_only: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        revision: String,
    },
    Member {
        #[serde(skip_serializing_if = "Option::is_none")]
        members_only: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    Outside {},
}

impl Relationship {
    fn valid(&self, actor: &str) -> bool {
        match self {
            Self::Owner {
                invitations, members, ..
            } => {
                let mut seen = BTreeSet::new();
                invitations.len() <= 100
                    && members.len() <= 100
                    && invitations.iter().chain(members).all(|entry| {
                        entry.member != actor
                            && member_key(&entry.member)
                            && valid_revision(&entry.revision)
                            && seen.insert(&entry.member)
                    })
            }
            Self::Invited { revision, .. } => valid_revision(revision),
            Self::Member { revision, .. } => revision.as_deref().is_none_or(valid_revision),
            Self::Outside {} => true,
        }
    }
}

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_play).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    if !input.params.is_empty() {
        return Err(invalid("membership accepts only a request body"));
    }
    let actor = auth::account_did(caller)?;
    let action = serde_json::from_slice(&input.body).map_err(|_| invalid("invalid membership request"))?;
    let request = command(action, actor)?;
    let reply = if request.members_only == Some(true) {
        if !members_play {
            return Err(XrpcError::NotFound);
        }
        let session = management::session(state, caller, input, actor).await?;
        member_table::send(state, &session, &request.world, tenor::NSID, &request, None).await?
    } else if matches!(caller, Caller::AppviewSession { .. }) {
        let session = management::session(state, caller, input, actor).await?;
        let target = state.client.world_target(&request.world).await.map_err(client_error)?;
        management::send_to_checked(
            state,
            &session,
            &target,
            tenor::NSID,
            &request,
            public_access(&request),
            || check_public(&state.pool, &request),
        )
        .await?
    } else {
        delegated(state, caller, input, &request).await?
    };
    let relationship: Relationship = serde_json::from_value(reply).map_err(|_| upstream())?;
    if !relationship.valid(actor) {
        return Err(upstream());
    }
    // Play can also discover a public World by DID. Don't release an old
    // public result (including a link target) if conversion has since begun.
    if let Relationship::Owner { members_only, .. }
    | Relationship::Member { members_only, .. }
    | Relationship::Invited { members_only, .. } = &relationship
        && let Some(expected) = request.members_only
        && *members_only != Some(expected)
    {
        if !expected || request.op.is_some() || *members_only != Some(false) {
            return Err(upstream());
        }
        let session = management::session(state, caller, input, actor).await?;
        let target = super::members_scene::controlled_target(state, &request.world).await?;
        session
            .delegation()
            .check(state, &target, tenor::NSID, public_access(&request))
            .await?;
    }
    Ok(Json(relationship).into_response())
}

// An invitation or membership can change between the owner's check and
// start. Keep cleanup possible without reopening posting. Tenor still checks
// the explicit public audience, including when a start receipt was lost.
fn public_access(request: &tenor::MembershipInput) -> release::Access<'_> {
    if request.members_only == Some(false)
        && matches!(
            request.action.as_str(),
            "status" | "cancel" | "decline" | "remove" | "leave"
        )
    {
        release::Access::Cleanup(&request.world)
    } else {
        release::Access::Open(&request.world)
    }
}

pub(super) async fn check_public(pool: &PgPool, request: &tenor::MembershipInput) -> Result<(), XrpcError> {
    let closed = if matches!(public_access(request), release::Access::Cleanup(_)) {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $1 AND started IS NOT NULL)",
        )
        .bind(&request.world)
        .fetch_one(pool)
        .await
    } else {
        cutoff::is_closed(pool, &request.world).await
    };
    if closed.map_err(|_| XrpcError::Internal)? {
        return Err(XrpcError::NotFound);
    }
    Ok(())
}

// A service-auth caller has no private browser session. Keep the original
// delegation for both checks; looking it up again could select a new login.
async fn delegated(
    state: &State,
    caller: &Caller,
    input: &Input,
    request: &tenor::MembershipInput,
) -> Result<serde_json::Value, XrpcError> {
    let (actor, session) = state.auth.delegated_session(caller, &input.headers).await?;
    let target = state.client.world_target(&request.world).await.map_err(client_error)?;
    let token = state
        .auth
        .pds()
        .scoped_service_token_by_ref(&session, target.audience(), tenor::NSID)
        .await
        .map_err(service_token_error)?;
    let body = serde_json::to_value(request).map_err(|_| XrpcError::Internal)?;
    check_public(&state.pool, request).await?;
    state
        .auth
        .check_delegated_rpc(&session, &actor, target.audience(), tenor::NSID)
        .await?;
    let reply = state
        .client
        .post(&target, &token, tenor::NSID, &body)
        .await
        .map_err(|error| match error {
            ClientError::InvalidRequest(_) => invalid("the World refused this membership request"),
            other => client_error(other),
        })?;
    // After dispatch a refused release must not discard the operation ID.
    release::Delegation {
        reference: session,
        actor: &actor,
        browser: None,
    }
    .check(state, &target, tenor::NSID, public_access(request))
    .await
    .map_err(|error| if request.op.is_some() { upstream() } else { error })?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Replaying a join or departure after an account switch could change
    /// another player's membership. A supplied target must not override it.
    #[test]
    fn personal_actions_require_the_displayed_actor_and_revision() {
        let player = "did:web:player.example";
        let other = "did:web:other.example";
        let parse = |value| serde_json::from_value(value).expect("valid JSON shape");
        for action in ["accept", "decline", "leave"] {
            let mut body = json!({"actor":player,"world":"did:web:world.example", "action":action,
                                 "revision":"first","op":"change"});
            assert!(command(parse(body.clone()), player).is_ok());
            assert!(matches!(
                command(parse(body.clone()), other),
                Err(XrpcError::Protocol { .. })
            ));
            body["member"] = json!(other);
            assert!(command(parse(body.clone()), player).is_err());
            body["member"] = serde_json::Value::Null;
            body["revision"] = serde_json::Value::Null;
            assert!(command(parse(body), player).is_err());
        }
    }

    /// A mismatched authority reply must not send owner-only fields to an invitee.
    #[test]
    fn only_owner_replies_may_contain_a_roster() {
        for status in ["outside", "member", "invited"] {
            let mut reply = json!({"status":status});
            if status == "invited" {
                reply["revision"] = json!("first");
            }
            assert!(serde_json::from_value::<Relationship>(reply.clone()).is_ok());
            reply["archived"] = json!(true);
            assert_eq!(
                serde_json::from_value::<Relationship>(reply.clone()).is_ok(),
                status != "outside"
            );
            reply.as_object_mut().unwrap().remove("archived");
            reply["members"] = json!([{"member":"did:web:another.example", "revision":"private"}]);
            assert!(serde_json::from_value::<Relationship>(reply).is_err());
        }
    }
}
