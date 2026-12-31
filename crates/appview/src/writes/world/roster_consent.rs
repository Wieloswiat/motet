//! A public World does not make a player's choice public. Use the same
//! hosted account and tenor checks as members-only play, even for status.

use std::sync::Arc;

use atproto_identity::validation::is_valid_did_method_plc;
use atproto_lexicon::validation::syntax::{validate_did, validate_tid};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_play_rosterconsent as host;
use motet_lexicons::at_motet_pilot_rosterconsent::{NSID, RosterConsentInput, RosterConsentOutput};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::{creation::no_store, invalid, management, member_table, turns, upstream};
use crate::api::State;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(METHOD, |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    if !state.client.conversion_configured() || !state.auth.member_scene_continuation_enabled() {
        return Err(XrpcError::NotFound);
    }
    let request = command(input)?;
    let session = management::session(state, caller, input, &request.actor).await?;
    let response = member_table::send(state, &session, &request.world, host::NSID, &request, None).await?;
    let reply: RosterConsentOutput = turns::response_body(response)?;
    if !matches(&request, &reply) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

fn command(input: &Input) -> Result<RosterConsentInput, XrpcError> {
    const INVALID: &str = "invalid roster sharing request";
    let request: RosterConsentInput = turns::command(input, INVALID)?;
    let valid = match (
        request.action.as_str(),
        request.op.as_deref(),
        request.revision.as_deref(),
        request.roster_revision.as_deref(),
    ) {
        ("status", None, None, None) => true,
        ("accept" | "revoke", Some(op), Some(choice), Some(roster)) => {
            validate_tid(op).is_ok()
                && (choice == "none" || validate_tid(choice).is_ok())
                && validate_tid(roster).is_ok()
        }
        _ => false,
    };
    if !valid
        || !request.extra.is_empty()
        || !is_valid_did_method_plc(&request.world)
        || validate_did(&request.actor).is_err()
        || request.actor == request.world
    {
        return Err(invalid(INVALID));
    }
    Ok(request)
}

fn matches(request: &RosterConsentInput, reply: &RosterConsentOutput) -> bool {
    if reply.actor != request.actor
        || reply.world != request.world
        || !reply.extra.is_empty()
        || validate_tid(&reply.roster_revision).is_err()
    {
        return false;
    }
    if request.action == "status" {
        return (reply.revision == "none" && !reply.consented) || validate_tid(&reply.revision).is_ok();
    }
    reply.consented == (request.action == "accept")
        && request.roster_revision.as_ref() == Some(&reply.roster_revision)
        && validate_tid(&reply.revision).is_ok()
        && request
            .revision
            .as_ref()
            .is_some_and(|last| last == "none" || last < &reply.revision)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
    const PLAYER: &str = "did:web:player.test";
    const ROSTER: &str = "3jzfcijpj2z2b";

    fn parse(body: &Value) -> Result<RosterConsentInput, XrpcError> {
        command(&Input {
            body: serde_json::to_vec(body).unwrap().into(),
            ..Input::default()
        })
    }

    /// A target field could turn a personal choice into a proxy vote. Missing
    /// revisions could apply a delayed click after a withdrawal or rejoin.
    #[test]
    fn personal_choices_must_pin_both_the_last_decision_and_the_roster() {
        let mut body = json!({"world":WORLD,"actor":PLAYER,"action":"status"});
        assert!(parse(&body).is_ok());
        body["op"] = json!("3jzfcijpj2z2c");
        assert!(parse(&body).is_err());
        body["revision"] = json!("none");
        body["rosterRevision"] = json!(ROSTER);
        for action in ["accept", "revoke"] {
            body["action"] = json!(action);
            assert!(parse(&body).is_ok());
            for field in ["op", "revision", "rosterRevision"] {
                let mut missing = body.clone();
                missing.as_object_mut().unwrap().remove(field);
                assert!(parse(&missing).is_err());
            }
        }
        body["member"] = json!("did:web:other.test");
        assert!(parse(&body).is_err());
    }

    /// A different player's choice or a stale receipt must not confirm a
    /// withdrawal. Even an otherwise valid receipt must never pass on a list.
    #[test]
    fn withdrawal_requires_a_new_choice_on_the_same_roster_for_this_player_only() {
        let request = parse(&json!({
            "world": WORLD, "actor": PLAYER, "action": "revoke",
            "revision": "3jzfcijpj2z2a", "rosterRevision": ROSTER, "op": "3jzfcijpj2z2c"
        }))
        .unwrap();
        let receipt = json!({
            "world": WORLD, "actor": PLAYER, "consented": false,
            "revision": "3jzfcijpj2z2d", "rosterRevision": ROSTER
        });
        assert!(matches(&request, &serde_json::from_value(receipt.clone()).unwrap()));
        for (field, value) in [
            ("actor", json!("did:web:other.test")),
            ("world", json!("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa")),
            ("consented", json!(true)),
            ("revision", json!("none")),
            ("revision", json!("3jzfcijpj2z27")),
            ("revision", json!("3jzfcijpj2z2a")),
            ("rosterRevision", json!("3jzfcijpj2z2e")),
            ("members", json!(["did:web:other.test"])),
        ] {
            let mut altered = receipt.clone();
            altered[field] = value;
            assert!(!matches(&request, &serde_json::from_value(altered).unwrap()));
        }
    }
}
