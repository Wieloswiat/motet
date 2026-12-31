//! Keep the roster on the owner’s side of the GM desk. A co-GM learns
//! only their own duties, never the other appointments.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_lexicon::validation::syntax::{validate_did, validate_record_key};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_gmroles::{GmRolesInput, GmRolesOutput, NSID};
use motet_lexicons::at_motet_pilot_play_gmroles as tenor;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::{creation::no_store, invalid, management, member_table, membership::valid_revision, turns, upstream};
use crate::api::State;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};
const DUTIES: [&str; 4] = ["scenes", "characters", "lore", "moderation"];

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_play).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    let form: GmRolesInput = turns::command(input, "invalid GM request")?;
    let session = management::session(state, caller, input, &form.actor).await?;
    if form.members_only && !members_play {
        return Err(XrpcError::NotFound);
    }
    let request = tenor::GmRolesInput {
        world: form.world,
        members_only: form.members_only,
        action: form.action,
        member: form.member,
        op: form.op,
        duties: form.duties,
        revision: form.revision,
        extra: form.extra,
    };
    if !valid_request(&request, &form.actor) {
        return Err(invalid("invalid GM request"));
    }
    let value = if request.members_only {
        member_table::send(state, &session, &request.world, tenor::NSID, &request, None).await?
    } else {
        management::send_public(state, &session, &request.world, tenor::NSID, &request).await?
    };
    let reply: GmRolesOutput = turns::response_body(value)?;
    if !matches(&request, &form.actor, &reply) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

pub(super) fn eligible(member: &str, world: &str, actor: &str) -> bool {
    member != actor && member != world && validate_did(member).is_ok() && validate_record_key(member).is_ok()
}

// Require the canonical order so the same grant cannot have two operation payloads.
fn valid_duties(duties: &[String]) -> bool {
    let mut remaining = DUTIES.into_iter();
    duties.iter().all(|duty| remaining.any(|known| known == duty))
}

fn valid_request(request: &tenor::GmRolesInput, actor: &str) -> bool {
    request.extra.is_empty()
        && validate_did(&request.world).is_ok()
        && request.world != actor
        && match request.action.as_str() {
            "status" => {
                request.op.is_none()
                    && request.member.is_none()
                    && request.revision.is_none()
                    && request.duties.is_none()
            }
            "set" => {
                request.op.as_deref().is_some_and(|op| validate_record_key(op).is_ok())
                    && request
                        .member
                        .as_deref()
                        .is_some_and(|member| eligible(member, &request.world, actor))
                    && request.revision.as_deref().is_some_and(valid_revision)
                    && request.duties.as_deref().is_some_and(valid_duties)
            }
            _ => false,
        }
}

fn matches(request: &tenor::GmRolesInput, actor: &str, reply: &GmRolesOutput) -> bool {
    if reply.actor != actor
        || reply.world != request.world
        || reply.members_only != request.members_only
        || !reply.extra.is_empty()
    {
        return false;
    }
    if !reply.owner {
        return request.action == "status" && reply.members.is_none() && valid_duties(&reply.duties);
    }
    // A replay returns current membership. The original target may already have left.
    let Some(members) = &reply.members else { return false };
    let mut seen = BTreeSet::new();
    reply.duties == DUTIES
        && members.len() <= 100
        && members.iter().all(|entry| {
            entry.extra.is_empty()
                && eligible(&entry.member, &request.world, actor)
                && seen.insert(&entry.member)
                && valid_revision(&entry.revision)
                && valid_duties(&entry.duties)
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ACTOR: &str = "did:web:owner.test";
    const WORLD: &str = "did:web:world.test";
    const MEMBER: &str = "did:web:player.test";

    /// Missing duties must not be interpreted as revocation. A grant must
    /// name one other member and the exact membership the owner saw.
    #[test]
    fn grants_are_unambiguous_and_can_only_replace_a_versioned_appointment() {
        let mut grant: tenor::GmRolesInput = serde_json::from_value(json!({
            "action": "set", "op": "appoint", "world": WORLD, "membersOnly": false,
            "member": MEMBER, "revision": "before", "duties": ["characters", "moderation"]
        }))
        .unwrap();
        assert!(valid_request(&grant, ACTOR));
        assert!(!valid_request(&grant, MEMBER));
        for duties in [vec!["lore", "lore"], vec!["lore", "scenes"], vec!["applications"]] {
            grant.duties = Some(duties.into_iter().map(str::to_owned).collect());
            assert!(!valid_request(&grant, ACTOR));
        }
        grant.duties = None;
        assert!(!valid_request(&grant, ACTOR));
        grant.duties = Some(Vec::new());
        assert!(valid_request(&grant, ACTOR));
        grant.revision = None;
        assert!(!valid_request(&grant, ACTOR));
    }

    /// An owner reply delivered to the wrong desk could leak the whole
    /// roster. A retry may see a changed roster but never conflicting rows.
    #[test]
    fn only_the_requested_owner_can_receive_one_current_appointment_per_member() {
        let status = serde_json::from_value(json!({
            "action": "status", "world": WORLD, "membersOnly": false
        }))
        .unwrap();
        let mut reply: GmRolesOutput = serde_json::from_value(json!({
            "world": WORLD, "actor": ACTOR, "membersOnly": false, "archived": false,
            "owner": true, "duties": DUTIES,
            "members": [{"member": MEMBER, "revision": "now", "duties": ["scenes"]}]
        }))
        .unwrap();
        assert!(matches(&status, ACTOR, &reply));
        assert!(!matches(&status, MEMBER, &reply));
        reply.members_only = true;
        assert!(!matches(&status, ACTOR, &reply));
        reply.members_only = false;
        reply.owner = false;
        assert!(!matches(&status, ACTOR, &reply));
        let mut entries = reply.members.take().unwrap();
        assert!(matches(&status, ACTOR, &reply));
        reply.owner = true;
        let duplicate = json!({"member": MEMBER, "revision": "other", "duties": []});
        entries.push(serde_json::from_value(duplicate).unwrap());
        reply.members = Some(entries);
        assert!(!matches(&status, ACTOR, &reply));
    }
}
