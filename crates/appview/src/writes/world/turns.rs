//! Only the World knows current membership, cast and availability. Keep these
//! replies out of the public scene projection, even for public Worlds.

use std::collections::BTreeSet;
use std::sync::Arc;

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_datetime, validate_did, validate_record_key};
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use chrono::{DateTime, TimeDelta, Utc};
use motet_lexicons::at_motet_pilot_play_away::{AwayInput, AwayOutput, Entry};
use motet_lexicons::at_motet_pilot_play_sceneturn::{SceneTurnInput, SceneTurnOutput};
use motet_lexicons::{
    at_motet_pilot_away as away, at_motet_pilot_memberaway as member_away, at_motet_pilot_memberturn as member_turn,
    at_motet_pilot_play_away as availability, at_motet_pilot_play_memberaway as member_availability,
    at_motet_pilot_play_memberturn as member_rotation, at_motet_pilot_play_sceneturn as rotation,
    at_motet_pilot_sceneturn as turn,
};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::de::DeserializeOwned;
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation as _;

use super::{Visibility, invalid, management, member_table, membership::valid_revision, upstream};
use crate::api::State;
use crate::writes::post::decode_input;

const TURN: Method = Method {
    nsid: turn::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 8192,
};
const AWAY: Method = Method {
    nsid: away::NSID,
    ..TURN
};
const MEMBER_TURN: Method = Method {
    nsid: member_turn::NSID,
    ..TURN
};
const MEMBER_AWAY: Method = Method {
    nsid: member_away::NSID,
    ..AWAY
};

pub(super) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(TURN, scene_turn).method(AWAY, |state, caller, input| {
        away_status(state, caller, input, Visibility::Public)
    })
}

pub(crate) fn register_members(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service
        .method(MEMBER_TURN, selected_turn)
        .method(MEMBER_AWAY, |state, caller, input| {
            away_status(state, caller, input, Visibility::Private)
        })
}

pub(super) fn command<T: DeserializeOwned>(input: &Input, message: &'static str) -> Result<T, XrpcError> {
    // Decode the original bytes so duplicate fields fail. Serde treats null
    // as missing, which could turn an invalid return date into indefinite Away.
    let form = decode_input(input, message)?;
    if input.body.windows(4).any(|s| s == b"null") {
        let fields: serde_json::Map<String, Value> = decode_input(input, message)?;
        if fields.values().any(Value::is_null) {
            return Err(invalid(message));
        }
    }
    Ok(form)
}

pub(super) fn response_body<T: DeserializeOwned>(value: Value) -> Result<T, XrpcError> {
    fn contains_null(v: &Value) -> bool {
        match v {
            Value::Null => true,
            Value::Object(object) => object.values().any(contains_null),
            Value::Array(values) => values.iter().any(contains_null),
            _ => false,
        }
    }
    if !value.is_object() || contains_null(&value) {
        return Err(upstream());
    }
    serde_json::from_value(value).map_err(|_| upstream())
}

fn member_did(world: &str, did: &str) -> bool {
    world != did && validate_did(did).is_ok() && validate_record_key(did).is_ok()
}

fn valid_operation(op: Option<&str>, revision: Option<&str>) -> bool {
    op.is_some_and(|id| validate_record_key(id).is_ok()) && revision.is_some_and(valid_revision)
}

async fn scene_turn(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: turn::SceneTurnInput = command(&input, "invalid turn request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let request = SceneTurnInput {
        world: form.world,
        scene: form.scene,
        action: form.action,
        op: form.op,
        revision: form.revision,
        swap_record: form.swap_record,
        target: form.target,
        extra: form.extra,
    };
    if !valid_turn(&request) {
        return Err(invalid("invalid turn request"));
    }
    let response = management::send(&state, &session, &request.world, rotation::NSID, &request).await?;
    Ok(Json(turn_reply(&request, &form.actor, response)?).into_response())
}

async fn selected_turn(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let form: member_turn::MemberTurnInput = command(&input, "invalid turn request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let choice = member_table::Choice::resolve(&state, &session, &form.id).await?;
    let space = choice.space()?;
    let request = SceneTurnInput {
        world: space.space_did.clone(),
        scene: space.space_key.as_str().into(),
        action: form.action,
        op: form.op,
        revision: form.revision,
        swap_record: form.swap_record,
        target: form.target,
        extra: form.extra,
    };
    if !valid_turn(&request) {
        return Err(invalid("invalid turn request"));
    }
    let response = member_table::send(
        &state,
        &session,
        &request.world,
        member_rotation::NSID,
        &request,
        Some(&choice),
    )
    .await?;
    Ok(Json(member_reply(form.id, &request, &form.actor, response)?).into_response())
}

// Only the private tenor echoes the authenticated actor. Verify it before
// applying the same field allowlists as public turns and Away.
fn member_status(response: Value, actor: &str) -> Result<Value, XrpcError> {
    let Value::Object(mut fields) = response else {
        return Err(upstream());
    };
    if !matches!(fields.remove("actor"), Some(Value::String(did)) if did == actor) {
        return Err(upstream());
    }
    Ok(Value::Object(fields))
}

fn member_reply(
    id: String,
    request: &SceneTurnInput,
    actor: &str,
    response: Value,
) -> Result<member_turn::MemberTurnOutput, XrpcError> {
    let reply = turn_reply(request, actor, member_status(response, actor)?)?;
    Ok(member_turn::MemberTurnOutput {
        id,
        scene_cid: reply.scene_cid,
        revision: reply.revision,
        days: reply.days,
        current: reply.current,
        due_at: reply.due_at,
        can_pass: reply.can_pass,
        can_assign: reply.can_assign,
        eligible: reply.eligible,
        archived: reply.archived,
        extra: serde_json::Map::new(),
    })
}

fn turn_reply(request: &SceneTurnInput, actor: &str, response: Value) -> Result<SceneTurnOutput, XrpcError> {
    let reply = response_body(response)?;
    if !matches_turn(request, actor, &reply) {
        return Err(upstream());
    }
    Ok(reply)
}

fn valid_turn(request: &SceneTurnInput) -> bool {
    request.extra.is_empty()
        && validate_did(&request.world).is_ok()
        && validate_record_key(&request.scene).is_ok()
        && request.target.is_some() == (request.action == "assign")
        && request
            .target
            .as_deref()
            .is_none_or(|did| member_did(&request.world, did))
        && match request.action.as_str() {
            "status" => request.op.is_none() && request.revision.is_none() && request.swap_record.is_none(),
            "pass" | "assign" => {
                valid_operation(request.op.as_deref(), request.revision.as_deref())
                    && request
                        .swap_record
                        .as_deref()
                        .is_some_and(|cid| cid.parse::<atproto_dasl::Cid>().is_ok())
            }
            _ => false,
        }
}

fn matches_turn(request: &SceneTurnInput, actor: &str, reply: &SceneTurnOutput) -> bool {
    // A replay returns the current turn. Even the signed cast and its CID may
    // have changed since the operation, but not the World or scene key.
    let archived = reply.archived.unwrap_or(false);
    if !reply.extra.is_empty()
        || reply.world != request.world
        || reply.scene != request.scene
        || reply.scene_cid.parse::<atproto_dasl::Cid>().is_err()
        || !valid_revision(&reply.revision)
        || reply.can_pass != (!archived && reply.current.as_deref() == Some(actor))
        || reply.can_assign != reply.eligible.is_some()
        || (archived && reply.can_assign)
        || (!archived && request.action == "assign" && !reply.can_assign)
        || reply.due_at.is_some() != reply.current.is_some()
    {
        return false;
    }
    let Some(days) = reply.days else {
        return request.action == "status" && reply.current.is_none() && !reply.can_assign;
    };
    if !matches!(days, 3 | 7 | 14)
        || reply
            .current
            .as_deref()
            .is_some_and(|did| !member_did(&reply.world, did))
        || reply
            .due_at
            .as_deref()
            .is_some_and(|time| validate_datetime(time, ValidateFlags::empty()).is_err())
    {
        return false;
    }
    let Some(eligible) = &reply.eligible else { return true };
    let mut seen = BTreeSet::new();
    eligible.len() <= 100
        && eligible
            .iter()
            .all(|did| member_did(&reply.world, did) && seen.insert(did))
        && reply
            .current
            .as_ref()
            .map_or_else(|| eligible.is_empty(), |did| seen.contains(did))
}

async fn away_status(
    state: Arc<State>,
    caller: Caller,
    input: Input,
    visibility: Visibility,
) -> Result<Response, XrpcError> {
    let form: away::AwayInput = command(&input, "invalid Away request")?;
    let session = management::session(&state, &caller, &input, &form.actor).await?;
    let request = AwayInput {
        world: form.world,
        action: form.action,
        op: form.op,
        revision: form.revision,
        note: form.note,
        until: form.until,
        extra: form.extra,
    };
    if !valid_away(&request, Utc::now()) {
        return Err(invalid("invalid Away request"));
    }
    // The procedures share their request format. Only the registered method
    // chooses between a federated World and the controlled members-only host.
    let response = match visibility {
        Visibility::Public => management::send(&state, &session, &request.world, availability::NSID, &request).await?,
        Visibility::Private => {
            member_table::send(
                &state,
                &session,
                &request.world,
                member_availability::NSID,
                &request,
                None,
            )
            .await?
        }
    };
    Ok(Json(away_reply(&request, &form.actor, &visibility, response)?).into_response())
}

fn away_reply(
    request: &AwayInput,
    actor: &str,
    visibility: &Visibility,
    response: Value,
) -> Result<AwayOutput, XrpcError> {
    let reply = response_body(match visibility {
        Visibility::Public => response,
        Visibility::Private => member_status(response, actor)?,
    })?;
    if !matches_away(request, actor, &reply, Utc::now()) {
        return Err(upstream());
    }
    Ok(reply)
}

fn valid_away(request: &AwayInput, now: DateTime<Utc>) -> bool {
    request.extra.is_empty()
        && validate_did(&request.world).is_ok()
        && (request.action == "set" || (request.until.is_none() && request.note.is_none()))
        && request.note.as_deref().is_none_or(valid_note)
        // Only the tenor knows whether this is a retry of an expired set.
        && request.until.as_deref().is_none_or(|value| return_time(value, now).is_some())
        && match request.action.as_str() {
            "status" | "list" => request.op.is_none() && request.revision.is_none(),
            "set" | "clear" => valid_operation(request.op.as_deref(), request.revision.as_deref()),
            _ => false,
        }
}

fn valid_note(note: &str) -> bool {
    (1..=1200).contains(&note.len())
        && note.trim() == note
        && note.graphemes(true).count() <= 300
        && note.chars().all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
}

fn return_time(value: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if !(value.ends_with('Z') || value.ends_with("+00:00")) {
        return None;
    }
    validate_datetime(value, ValidateFlags::empty()).ok()?;
    let time = DateTime::parse_from_rfc3339(value).ok()?.to_utc();
    (time <= now + TimeDelta::days(365)).then_some(time)
}

fn matches_away(request: &AwayInput, actor: &str, reply: &AwayOutput, now: DateTime<Utc>) -> bool {
    let active = |entry: &Entry| {
        entry.extra.is_empty()
            && member_did(&request.world, &entry.did)
            && entry.note.as_deref().is_none_or(valid_note)
            && entry
                .until
                .as_deref()
                .is_none_or(|value| return_time(value, now).is_some_and(|time| now < time))
    };
    if !reply.extra.is_empty()
        || reply.world != request.world
        || !valid_revision(&reply.revision)
        || reply.entries.is_some() != (request.action == "list")
        || reply
            .own
            .as_ref()
            .is_some_and(|entry| entry.did != actor || !active(entry))
    {
        return false;
    }
    let Some(entries) = &reply.entries else { return true };
    let mut seen = BTreeSet::new();
    entries.len() <= 256
        && entries.iter().all(|entry| active(entry) && seen.insert(&entry.did))
        && entries.iter().find(|entry| entry.did == actor) == reply.own.as_ref()
}

#[cfg(test)]
mod tests {
    use atproto_dasl::cid::compute_cid;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    const WORLD: &str = "did:web:world.test";
    const PLAYER: &str = "did:web:player.test";
    const OTHER: &str = "did:web:other.test";

    /// A replay can see a later cast and a different current player. It must not
    /// give the old player a pass button or include the GM's assignment list.
    #[test]
    fn current_turn_is_bound_to_the_scene_and_the_displayed_actor() {
        let request: SceneTurnInput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "action": "pass", "op": "first", "revision": "old",
            "swapRecord": compute_cid(b"first scene version").to_string(),
        }))
        .unwrap();
        let mut reply: SceneTurnOutput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "sceneCid": compute_cid(b"later scene version").to_string(),
            "revision": "later", "days": 7, "current": OTHER, "dueAt": "2026-01-02T03:04:05Z",
            "canAssign": false, "canPass": false,
        }))
        .unwrap();
        assert!(valid_turn(&request));
        assert!(matches_turn(&request, PLAYER, &reply));
        assert!(!matches_turn(&request, OTHER, &reply));
        reply.eligible = Some(vec![OTHER.into()]);
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.can_assign = true;
        assert!(matches_turn(&request, PLAYER, &reply));
        reply.scene = "garden".into();
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.scene.clone_from(&request.scene);
        reply.current = None;
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.due_at = None;
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.eligible = Some(vec![]);
        assert!(matches_turn(&request, PLAYER, &reply));
        reply.days = None;
        assert!(!matches_turn(&request, PLAYER, &reply));
    }

    /// A late response from another scene must not reveal that scene's
    /// players under a new choice. Only the browser session supplies the ID.
    #[test]
    fn private_turns_return_the_choice_not_the_repo_address() {
        let id = Uuid::new_v4().to_string();
        let request: SceneTurnInput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "action": "status",
        }))
        .unwrap();
        let reply = json!({
            "actor": PLAYER, "world": WORLD, "scene": "gate", "sceneCid": compute_cid(b"gate").to_string(),
            "revision": "latest", "days": 14, "current": PLAYER, "dueAt": "2026-01-02T03:04:05Z",
            "canAssign": false, "canPass": true,
        });
        let present = |value| member_reply(id.clone(), &request, PLAYER, value);
        let shown = serde_json::to_value(present(reply.clone()).unwrap()).unwrap();
        assert_eq!(shown["id"], id);
        assert_eq!(shown["sceneCid"], reply["sceneCid"]);
        assert!(shown.get("actor").is_none());
        assert!(shown.get("world").is_none());
        assert!(shown.get("scene").is_none());
        for (field, replacement) in [("world", OTHER), ("scene", "garden"), ("id", "forged")] {
            let mut other = reply.clone();
            other[field] = json!(replacement);
            assert_eq!(present(other), Err(upstream()));
        }
    }

    /// Neither the owner nor the requesting player is up. Checking only
    /// canPass would give the player the owner's assignment list.
    #[test]
    fn private_assignment_lists_require_the_requesting_actors_reply() {
        let request: SceneTurnInput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "action": "status",
        }))
        .unwrap();
        let owner = "did:web:owner.test";
        let mut reply = json!({
            "world": WORLD, "scene": "gate", "sceneCid": compute_cid(b"gate").to_string(),
            "revision": "latest", "days": 14, "current": OTHER, "dueAt": "2026-01-02T03:04:05Z",
            "canAssign": true, "canPass": false, "eligible": [OTHER, PLAYER],
        });
        let present = |actor, value| member_reply(Uuid::new_v4().to_string(), &request, actor, value);
        assert_eq!(present(PLAYER, reply.clone()), Err(upstream()));
        reply["actor"] = json!(owner);
        assert_eq!(present(PLAYER, reply.clone()), Err(upstream()));
        assert!(present(owner, reply).is_ok());
    }

    /// An empty own entry is not an identity check. Another member's
    /// current Away revision must not be used by a player who is also here.
    #[test]
    fn private_away_requires_an_actor_even_without_a_personal_note() {
        let request: AwayInput = serde_json::from_value(json!({"world": WORLD, "action": "status"})).unwrap();
        let present = |value| away_reply(&request, PLAYER, &Visibility::Private, value);
        let mut reply = json!({"world": WORLD, "revision": "fresh"});
        assert_eq!(present(reply.clone()), Err(upstream()));
        reply["actor"] = json!(OTHER);
        assert_eq!(present(reply.clone()), Err(upstream()));
        reply["actor"] = json!(PLAYER);
        let shown = serde_json::to_value(present(reply).unwrap()).unwrap();
        assert_eq!(shown, json!({"world": WORLD, "revision": "fresh"}));
    }

    /// An owner can retry a successful assignment after archiving. The current
    /// player must not receive another pass button or the GM's eligibility list.
    #[test]
    fn archived_assignment_replay_is_read_only_even_for_the_current_player() {
        let cid = compute_cid(b"gate").to_string();
        let request: SceneTurnInput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "action": "assign", "op": "second", "revision": "old",
            "swapRecord": cid, "target": PLAYER,
        }))
        .unwrap();
        let mut reply: SceneTurnOutput = serde_json::from_value(json!({
            "world": WORLD, "scene": "gate", "sceneCid": cid, "archived": true,
            "revision": "later", "days": 3, "current": PLAYER, "dueAt": "2026-01-02T03:04:05Z",
            "canAssign": false, "canPass": false,
        }))
        .unwrap();
        assert!(matches_turn(&request, PLAYER, &reply));
        reply.can_pass = true;
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.can_pass = false;
        reply.can_assign = true;
        reply.eligible = Some(vec![PLAYER.into()]);
        assert!(!matches_turn(&request, PLAYER, &reply));
        reply.archived = None;
        reply.can_pass = true;
        assert!(matches_turn(&request, PLAYER, &reply));
    }

    /// Even a one-entry list leaks another player's note if a personal status
    /// accepts it. The list also cannot contain expired or extra private fields.
    #[test]
    fn only_a_list_can_return_another_players_active_away_note() {
        let now = "2026-01-01T00:00:00Z".parse().unwrap();
        let mut request: AwayInput = serde_json::from_value(json!({"world":WORLD,"action":"list"})).unwrap();
        let mut reply: AwayOutput = serde_json::from_value(json!({
            "world":WORLD,"revision":"fresh",
            "entries":[{"did":OTHER, "note":"On leave", "until":"2026-01-02T00:00:00Z"}]
        }))
        .unwrap();
        assert!(matches_away(&request, PLAYER, &reply, now));
        assert!(!matches_away(&request, PLAYER, &reply, now + TimeDelta::days(1)));
        request.action = "status".into();
        assert!(!matches_away(&request, PLAYER, &reply, now));
        reply.own = reply.entries.take().unwrap().pop();
        assert!(!matches_away(&request, PLAYER, &reply, now));
        assert!(matches_away(&request, OTHER, &reply, now));
        reply
            .own
            .as_mut()
            .unwrap()
            .extra
            .insert("roster".into(), json!([PLAYER]));
        assert!(!matches_away(&request, OTHER, &reply, now));
    }

    /// Treating a null return date as omitted would make a temporary absence
    /// permanent. A literal 'null' in a note must still be accepted.
    #[test]
    fn indefinite_away_requires_an_omitted_return_date() {
        let mut value = json!({
            "world":WORLD, "action":"set", "op":"travel", "revision":"current", "note":"null"
        });
        let now = "2026-01-03T00:00:00Z".parse().unwrap();
        let parse = |value: &Value| {
            let input = Input {
                body: serde_json::to_vec(value).unwrap().into(),
                ..Input::default()
            };
            command::<AwayInput>(&input, "invalid Away request").is_ok_and(|request| valid_away(&request, now))
        };
        assert!(parse(&value));
        value["until"] = Value::Null;
        assert!(!parse(&value));
        value["until"] = json!("2027-01-04T00:00:00Z");
        assert!(!parse(&value));
        // A retry can arrive after the original absence ended.
        value["until"] = json!("2026-01-02T00:00:00Z");
        assert!(parse(&value));
        value["action"] = json!("clear");
        assert!(!parse(&value));
    }
}
