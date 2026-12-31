//! The browser selects a scene, not an address. The World checks the current
//! manager and scene version under its write lock, including on retries.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_identity::resolve::{InputType, parse_input};
use atproto_lexicon::validation::syntax::{validate_record_key, validate_tid};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::{
    at_motet_pilot_membersceneedit as editor, at_motet_pilot_play_membersceneedit as tenor, valid_member_roles,
    valid_member_selections,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use super::{
    creation::no_store, invalid, management, member_table::Choice, member_worlds, members_scene, turns, upstream,
};
use crate::api::State;
use crate::auth::scene_continuation::ContinuationError;
use crate::private_spaces::{continuation_wire, credential::ReaderError};

const METHOD: Method = Method {
    nsid: editor::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 64 * 1024,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(METHOD, |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let form: editor::MemberSceneEditInput = turns::command(input, "invalid scene edit")?;
    let session = management::session(state, caller, input, &form.actor).await?;
    let choice = Choice::resolve(state, &session, &form.id).await?;
    let space = choice.space()?;
    if !valid_edit(&form, &space.space_did) {
        return Err(invalid("invalid scene edit"));
    }
    let require_member = || member_worlds::require_private_session(state, session.headers, session.actor);
    require_member().await?;
    let target = members_scene::controlled_target(state, &space.space_did).await?;
    let client = state.client.roster_client(state.auth.pds()).map_err(|_| upstream())?;
    let reader = client
        .begin_selected_reader(&session.reference, choice.selection())
        .await
        .map_err(|error| reader_error(&error))?;
    let request = tenor::MemberSceneEditInput {
        world: space.space_did.clone(),
        scene: space.space_key.as_str().into(),
        generation: reader.generation().encode(),
        action: form.action,
        op: form.op,
        swap_record: form.swap_record,
        cast: form.cast,
        retained_roles: form.retained_roles,
        member_characters: form.member_characters,
        extra: form.extra,
    };
    // Both service-token issuance and the edit can outlast the original
    // grant. Check the same credential, then the cancellable browser choice.
    let recheck = || async {
        reader.recheck_reader().await.map_err(|error| reader_error(&error))?;
        require_member().await?;
        choice.recheck(state, &session, &request.world).await
    };
    let response = management::send_to_checked(
        state,
        &session,
        &target,
        tenor::NSID,
        &request,
        super::release::Access::Members,
        recheck,
    )
    .await?;
    Ok(Json(checked_reply(form.id, session.actor, &request, response)?).into_response())
}

pub(super) fn reader_error(error: &ReaderError) -> XrpcError {
    match error {
        ReaderError::Session => XrpcError::AuthRequired,
        ReaderError::ConsentRequired | ReaderError::GrantChanged => {
            continuation_wire::error(&ContinuationError::ConsentRequired)
        }
        ReaderError::NotFound | ReaderError::Audience => XrpcError::NotFound,
        _ => upstream(),
    }
}

fn valid_cast(cast: &[String], world: &str) -> bool {
    let mut seen = BTreeSet::new();
    (1..=100).contains(&cast.len())
        && cast.iter().all(|did| {
            did != world
                && seen.insert(did)
                && matches!(parse_input(did), Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == *did)
        })
}

fn valid_edit(form: &editor::MemberSceneEditInput, world: &str) -> bool {
    if !form.extra.is_empty() {
        return false;
    }
    let editing = match (form.op.as_deref(), form.swap_record.as_deref()) {
        (None, None) => false,
        (Some(op), Some(cid)) if validate_record_key(op).is_ok() && cid.parse::<atproto_dasl::Cid>().is_ok() => true,
        _ => return false,
    };
    match (&form.cast, &form.retained_roles, &form.member_characters) {
        (None, None, None) => matches!(
            (form.action.as_str(), editing),
            ("status", false) | ("close" | "reopen", true)
        ),
        (Some(cast), Some(keep), Some(add)) if form.action == "set" && editing => {
            let mut ids = BTreeSet::new();
            valid_cast(cast, world)
                && keep.len() + add.len() <= 100
                && valid_member_selections(add)
                && keep.iter().all(|id| validate_tid(id).is_ok() && ids.insert(id))
                && add.iter().all(|role| !ids.contains(&role.id))
        }
        _ => false,
    }
}

fn checked_reply(
    id: String,
    actor: &str,
    request: &tenor::MemberSceneEditInput,
    response: Value,
) -> Result<editor::MemberSceneEditOutput, XrpcError> {
    let reply: tenor::MemberSceneEditOutput = turns::response_body(response)?;
    // A replay can return a later edit. Verify the operation and current
    // assignments, not equality with an obsolete cast or open state.
    if !reply.extra.is_empty()
        || reply.actor != actor
        || reply.world != request.world
        || reply.scene != request.scene
        || reply.generation != request.generation
        || reply.op != request.op
        || reply.scene_cid.parse::<atproto_dasl::Cid>().is_err()
        || request.swap_record.as_ref() == Some(&reply.scene_cid)
        || !valid_cast(&reply.cast, &reply.world)
        || !reply.cast.contains(&reply.opener)
        || !valid_member_roles(&reply.member_roles, &reply.cast)
        || !matches!(reply.turn_days, None | Some(3 | 7 | 14))
    {
        return Err(upstream());
    }
    Ok(editor::MemberSceneEditOutput {
        id,
        actor: reply.actor,
        world: reply.world,
        scene_cid: reply.scene_cid,
        cast: reply.cast,
        member_roles: reply.member_roles,
        opener: reply.opener,
        closed: reply.closed,
        archived: reply.archived,
        turn_days: reply.turn_days,
        op: reply.op,
        extra: reply.extra,
    })
}

#[cfg(test)]
mod tests {
    use atproto_dasl::cid::compute_cid;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    const OWNER: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
    const PLAYER: &str = "did:plc:cccccccccccccccccccccccc";

    /// Omitting assignments must not silently clear them. A retained ID and
    /// a new revision of the same card would leave the byline ambiguous.
    #[test]
    fn edits_require_an_explicit_cast_and_disjoint_assignments_without_an_address() {
        let keep = "3k5c5oqqa2222";
        let add = "3k5c5oqqa2223";
        let edit = json!({
            "actor": OWNER, "id": Uuid::new_v4(), "op": "second", "action": "set",
            "swapRecord": compute_cid(b"prior").to_string(), "cast": [PLAYER, OWNER],
            "retainedRoles": [keep], "memberCharacters": [{"id":add, "revision":"3k5c5oqqa2224"}]
        });
        let accepts = |request: &Value| {
            let input = Input {
                body: request.to_string().into(),
                ..Input::default()
            };
            turns::command(&input, "invalid edit").is_ok_and(|form| valid_edit(&form, WORLD))
        };
        assert!(accepts(&edit));
        for field in ["op", "swapRecord", "cast", "memberCharacters", "retainedRoles"] {
            let mut missing = edit.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(!accepts(&missing));
        }
        for (field, replacement) in [
            ("world", json!(WORLD)),
            ("scene", json!("3k5c5oqqa2225")),
            ("generation", json!("3k5c5oqqa2226")),
            ("cast", json!([OWNER, OWNER])),
            ("cast", json!([WORLD])),
            ("retainedRoles", json!([add])),
            (
                "memberCharacters",
                json!([{"id":add, "revision":"3k5c5oqqa2224", "name":"Invented"}]),
            ),
            ("action", json!("close")),
            ("swapRecord", json!("stale")),
        ] {
            let mut other = edit.clone();
            other[field] = replacement;
            assert!(!accepts(&other));
        }
    }

    /// A replay can see a later reopening. It may not expose another scene's
    /// cast, confirm another operation or forward fields from a private sheet.
    #[test]
    fn replays_only_confirm_the_requested_operation_in_the_original_scene_generation() {
        let previous = compute_cid(b"first").to_string();
        let request = serde_json::from_value(json!({
            "world": WORLD, "scene":"3k5c5oqqa2222", "generation":"3k5c5oqqa2223",
            "action":"close", "op":"pause", "swapRecord":previous,
        }))
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let present = |value| checked_reply(id.clone(), OWNER, &request, value);
        let role = json!({"id":"3k5c5oqqa2224", "author":PLAYER, "name":"Birch"});
        let reply = json!({
            "world": WORLD, "scene":"3k5c5oqqa2222", "generation":"3k5c5oqqa2223", "actor": OWNER,
            "sceneCid":compute_cid(b"later").to_string(), "op":"pause", "opener":OWNER,
            "cast":[OWNER, PLAYER], "memberRoles":[role], "closed":false, "archived":true,
        });
        let shown = serde_json::to_value(present(reply.clone()).unwrap()).unwrap();
        assert_eq!(shown["id"], id);
        assert_eq!(shown["closed"], false);
        assert_eq!(shown["archived"], true);
        assert!(shown.get("scene").is_none());
        assert!(shown.get("generation").is_none());
        for (field, replacement) in [
            ("actor", json!(PLAYER)),
            ("scene", json!("3k5c5oqqa2225")),
            ("world", json!(PLAYER)),
            ("generation", json!("3k5c5oqqa2226")),
            ("op", json!("another")),
            ("sceneCid", json!(previous)),
            ("cast", json!([OWNER])),
            ("memberRoles", json!([role, role])),
            ("sheet", json!("Private")),
        ] {
            let mut other = reply.clone();
            other[field] = replacement;
            assert_eq!(present(other), Err(upstream()));
        }
    }
}
