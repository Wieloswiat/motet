//! A World moderator can change play here, not read reports sent to Motet.
//! Even in a public World the host's list belongs only to this moderator.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_lexicon::validation::syntax::{validate_did, validate_record_key};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_play_worldmoderation as host;
use motet_lexicons::at_motet_pilot_worldmoderation::{NSID, WorldModerationInput, WorldModerationOutput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use super::{
    creation::no_store, gm_roles::eligible, invalid, management, member_table, membership::valid_revision, turns,
    upstream,
};
use crate::api::State;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_play).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    let (actor, request) = command(input)?;
    let session = management::session(state, caller, input, &actor).await?;
    let response = if request.members_only {
        if !members_play {
            return Err(XrpcError::NotFound);
        }
        member_table::send(state, &session, &request.world, host::NSID, &request, None).await?
    } else {
        management::send_public(state, &session, &request.world, host::NSID, &request).await?
    };
    Ok(Json(checked_reply(&request, &actor, response)?).into_response())
}

fn command(input: &Input) -> Result<(String, host::WorldModerationInput), XrpcError> {
    const INVALID: &str = "invalid World moderation request";
    let form: WorldModerationInput = turns::command(input, INVALID)?;
    let valid = match (
        form.action.as_str(),
        form.member.as_deref(),
        form.op.as_deref(),
        form.revision.as_deref(),
    ) {
        ("status", None, None, None) => true,
        ("suspend" | "reinstate", Some(member), Some(op), Some(revision)) => {
            eligible(member, &form.world, &form.actor) && validate_record_key(op).is_ok() && valid_revision(revision)
        }
        _ => false,
    };
    if !valid || !form.extra.is_empty() || validate_did(&form.world).is_err() || form.world == form.actor {
        return Err(invalid(INVALID));
    }
    let request = host::WorldModerationInput {
        world: form.world,
        members_only: form.members_only,
        action: form.action,
        op: form.op,
        member: form.member,
        revision: form.revision,
        extra: form.extra,
    };
    Ok((form.actor, request))
}

fn checked_reply(
    request: &host::WorldModerationInput,
    actor: &str,
    value: Value,
) -> Result<WorldModerationOutput, XrpcError> {
    let reply: WorldModerationOutput = turns::response_body(value)?;
    if reply.actor != actor
        || reply.world != request.world
        || reply.members_only != request.members_only
        || !reply.extra.is_empty()
        || reply.members.len() > 100
    {
        return Err(upstream());
    }
    // On retry, a player may have left or another moderator may have reversed the suspension.
    let mut seen = BTreeSet::new();
    for entry in &reply.members {
        if !entry.extra.is_empty()
            || !eligible(&entry.member, &request.world, actor)
            || !seen.insert(&entry.member)
            || !valid_revision(&entry.revision)
        {
            return Err(upstream());
        }
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ACTOR: &str = "did:web:moderator.test";
    const WORLD: &str = "did:web:world.test";
    const MEMBER: &str = "did:web:player.test";

    /// Forward exactly the reviewed suspension, not an unversioned change,
    /// a self-target or a report accidentally attached to the request.
    #[test]
    fn only_a_pinned_change_to_another_player_reaches_the_world() {
        let parse = |value: &Value| {
            command(&Input {
                body: value.to_string().into(),
                ..Input::default()
            })
        };
        let form = json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "action":"suspend",
            "member":MEMBER, "revision":"before", "op":"pause"
        });
        let (actor, request) = parse(&form).unwrap();
        assert_eq!(actor, ACTOR);
        let mut expected = form.clone();
        expected.as_object_mut().unwrap().remove("actor");
        assert_eq!(serde_json::to_value(request).unwrap(), expected);
        for (field, value) in [
            ("action", json!("status")),
            ("member", json!(ACTOR)),
            ("member", json!(WORLD)),
            ("op", json!("")),
            ("revision", Value::Null),
            ("note", json!("private report")),
        ] {
            let mut bad = form.clone();
            bad[field] = value;
            assert!(parse(&bad).is_err());
        }
    }

    /// A valid decision may already have been reversed. A historical row,
    /// extra notes or a list from another desk must not reach the moderator.
    #[test]
    fn retries_can_return_only_one_current_status_per_player_for_this_desk() {
        let request = serde_json::from_value(json!({
            "world":WORLD, "membersOnly":true, "action":"suspend", "member":MEMBER,
            "revision":"before", "op":"pause"
        }))
        .unwrap();
        let mut reply = json!({
            "world":WORLD, "actor":ACTOR, "membersOnly":true, "archived":false, "owner":false,
            "members":[{"member":MEMBER, "revision":"newer", "suspended":false}]
        });
        assert!(checked_reply(&request, ACTOR, reply.clone()).is_ok());
        for (field, value) in [
            ("actor", json!("did:web:other.test")),
            ("world", json!("did:web:other.test")),
            ("membersOnly", json!(false)),
            ("reports", json!([])),
        ] {
            let mut bad = reply.clone();
            bad[field] = value;
            assert_eq!(checked_reply(&request, ACTOR, bad).unwrap_err(), upstream());
        }
        let mut leaked = reply.clone();
        leaked["members"][0]["note"] = json!("private decision");
        assert_eq!(checked_reply(&request, ACTOR, leaked).unwrap_err(), upstream());
        reply["members"]
            .as_array_mut()
            .unwrap()
            .push(json!({"member":MEMBER, "revision":"older", "suspended":true}));
        assert_eq!(checked_reply(&request, ACTOR, reply).unwrap_err(), upstream());
    }
}
