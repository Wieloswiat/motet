//! Review status is private even when the character is public. The World
//! checks the listing or private sheet; only the AppView indexes public cards.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_dasl::Cid;
use atproto_lexicon::validation::syntax::validate_tid;
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_characterreview::{CharacterReviewInput, CharacterReviewOutput, NSID};
use motet_lexicons::at_motet_pilot_play_characterreview as host;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::{client_error, creation::no_store, invalid, management, member_table, turns, upstream};
use crate::api::{State, valid_did};
use crate::writes::{characters, client::ClientError};

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};

pub(crate) fn register(service: Service<Arc<State>>, members_enabled: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_enabled).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_enabled: bool) -> Result<Response, XrpcError> {
    let form: CharacterReviewInput = turns::command(input, "invalid character review")?;
    let session = management::session(state, caller, input, &form.actor).await?;
    let request = host::CharacterReviewInput {
        world: form.world,
        members_only: form.members_only,
        action: form.action,
        op: form.op,
        version: form.version,
        author: form.author,
        id: form.id,
        cid: form.cid,
        revision: form.revision,
        extra: form.extra,
    };
    if !request.valid(&form.actor) {
        return Err(invalid("invalid character review"));
    }
    let response = if request.members_only {
        if !members_enabled {
            return Err(XrpcError::NotFound);
        }
        member_table::send(state, &session, &request.world, host::NSID, &request, None).await?
    } else {
        let target = state.client.world_target(&request.world).await.map_err(client_error)?;
        management::send_to_checked(
            state,
            &session,
            &target,
            host::NSID,
            &request,
            super::release::Access::History(&request.world),
            || check_card(state, &request),
        )
        .await?
    };
    let reply: CharacterReviewOutput = turns::response_body(response)?;
    if !matches(&request, &form.actor, &reply) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

async fn check_card(state: &State, request: &host::CharacterReviewInput) -> Result<(), XrpcError> {
    // Withdrawal and removal must remain possible after an edit or deletion.
    if !matches!(request.action.as_str(), "request" | "approve" | "reinstate") {
        return Ok(());
    }
    let (Some(author), Some(id), Some(cid)) = (&request.author, &request.id, &request.cid) else {
        return Err(invalid("missing public card"));
    };
    match characters::current_public_card(state, author, id).await {
        Ok(card) if card.cid == *cid => Ok(()),
        Ok(_) | Err(XrpcError::NotFound) => Err(client_error(ClientError::Conflict)),
        Err(error) => Err(error),
    }
}

fn matches(request: &host::CharacterReviewInput, actor: &str, reply: &CharacterReviewOutput) -> bool {
    if reply.actor != actor
        || reply.world != request.world
        || reply.members_only != request.members_only
        || !reply.extra.is_empty()
        || validate_tid(&reply.version).is_err()
        || (reply.owner && !reply.reviewer)
        || (!reply.enabled && !reply.entries.is_empty())
        || reply.entries.len() > 100
    {
        return false;
    }
    // An exact retry returns today's list, not the original decision.
    let mut seen = BTreeSet::new();
    reply.entries.iter().all(|entry| {
        entry.extra.is_empty()
            && (reply.reviewer || entry.author == actor)
            && entry.author != reply.world
            && valid_did(&entry.author)
            && validate_tid(&entry.id).is_ok()
            && seen.insert((&entry.author, &entry.id))
            && matches!(entry.status.as_str(), "pending" | "approved" | "declined" | "retired")
            && match (&entry.cid, &entry.revision) {
                (Some(cid), None) => !reply.members_only && cid.parse::<Cid>().is_ok(),
                (None, Some(revision)) => reply.members_only && validate_tid(revision).is_ok(),
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use atproto_dasl::compute_cid_from_json;
    use serde_json::json;

    use super::*;

    /// The public card itself is visible. An unrelated player's pending request is not,
    /// even if the host incorrectly mixes it into the player's own list.
    #[test]
    fn only_a_reviewer_can_receive_other_players_requests() {
        let world = "did:web:world.test";
        let actor = "did:web:player.test";
        let list = serde_json::from_value(json!({"world":world,"membersOnly":false,"action":"list"})).unwrap();
        let cid = compute_cid_from_json(&json!({"name":"Tern"})).unwrap().to_string();
        let mut reply: CharacterReviewOutput = serde_json::from_value(json!({
            "actor":actor,"world":world,"membersOnly":false,"owner":false,"reviewer":false,
            "archived":false,"enabled":true,"version":"3jzfcijpj2z2b","entries":[
                {"author":actor,"id":"3jzfcijpj2z2a","cid":cid,"status":"pending"}
            ]
        }))
        .unwrap();
        assert!(matches(&list, actor, &reply));
        let mut other = reply.entries[0].clone();
        other.author = "did:web:other.test".into();
        reply.entries.push(other);
        assert!(!matches(&list, actor, &reply));
        reply.reviewer = true;
        assert!(matches(&list, actor, &reply));
        assert!(!matches(&list, "did:web:other.test", &reply));
        reply.entries[1].extra.insert("notes".into(), json!("private"));
        assert!(!matches(&list, actor, &reply));
    }

    /// A response from the wrong World or a duplicate entry could attach
    /// approval to an unreviewed private sheet with the same ID.
    #[test]
    fn private_sheet_has_one_decision_for_one_version_in_the_selected_world() {
        let world = "did:web:world.test";
        let actor = "did:web:player.test";
        let mut list: host::CharacterReviewInput = serde_json::from_value(json!({
            "world":world,"membersOnly":true,"action":"list"
        }))
        .unwrap();
        let mut reply: CharacterReviewOutput = serde_json::from_value(json!({
            "actor":actor,"world":world,"membersOnly":true,"owner":false,"reviewer":false,
            "archived":false,"enabled":true,"version":"3jzfcijpj2z2b","entries":[
                {"author":actor,"id":"3jzfcijpj2z2a","revision":"3jzfcijpj2z2a","status":"approved"}
            ]
        }))
        .unwrap();
        assert!(matches(&list, actor, &reply));
        list.members_only = false;
        assert!(!matches(&list, actor, &reply));
        list.members_only = true;
        list.world = "did:web:other.test".into();
        assert!(!matches(&list, actor, &reply));
        list.world = world.into();
        let mut newer = reply.entries[0].clone();
        newer.revision = Some("3jzfcijpj2z2c".into());
        newer.status = "pending".into();
        reply.entries.push(newer);
        assert!(!matches(&list, actor, &reply));
        reply.entries.remove(0);
        assert!(matches(&list, actor, &reply));
        reply.entries[0].revision = None;
        assert!(!matches(&list, actor, &reply));
    }
}
