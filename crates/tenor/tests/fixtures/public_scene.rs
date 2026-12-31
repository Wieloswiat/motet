use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_scenetools::NSID as TOOLS;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use serde_json::{Value, json};

use super::{
    CONTROLS, Fixture, MEMBER, OPEN, OWNER, PLAYER, SET_CAST, STRANGER, WORLD, character_review, gm_roles, management,
    scene_tools,
    turns::{self, succeed},
};

const GATE: &str = "3jzfcijpj2z2a";
const WATCH: &str = "3jzfcijpj2z2b";

async fn catalogue(f: &Fixture, op: &str, gate_archived: bool) {
    let settings = succeed(f, MANAGE, management::get(), OWNER).await;
    let mut edit = management::save(op, &settings);
    let config = edit
        .pointer_mut("/details/config")
        .and_then(Value::as_object_mut)
        .expect("World settings include a config object");
    config.insert(
        "locations".into(),
        json!([{"id":GATE,"name":"Gate","archived":gate_archived}]),
    );
    config.insert("arcs".into(), json!([{"id":WATCH,"name":"Night watch"}]));
    succeed(f, MANAGE, edit, OWNER).await;
}

fn edit(scene: &Value, op: &str, cast: &[&str]) -> Value {
    json!({"world":WORLD,"scene":scene["scene"],"swapRecord":scene["cid"],"op":op,"cast":cast})
}

/// A malformed move must not commit even the cast half. An older client can
/// still edit a scene at an archived location without choosing it again.
#[tokio::test]
async fn placement_uses_live_ids_and_preserves_omitted_axes() {
    let mut f = Fixture::public().await;
    catalogue(&f, "initial", false).await;
    let opened = turns::open(&f, &[PLAYER]).await;
    let key = opened["scene"].as_str().unwrap();
    let mut request = edit(&opened, "move", &[MEMBER]);
    for invalid in [
        Value::Null,
        json!({}),
        json!([WATCH, GATE]),
        json!({"location":null,"arc":WATCH}),
        json!({"arc":""}),
        json!({"location":GATE,"arch":WATCH}),
        json!({"location":"Gate"}),
        json!({"location":WATCH}),
        json!({"location":GATE,"arc":"3jzfcijpj2z2c"}),
    ] {
        request["moveTo"] = invalid;
        assert_eq!(
            f.post(SET_CAST, request.clone(), OWNER).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(f.get_scene(key).await["cid"], opened["cid"]);
    assert_eq!(f.admit(key, MEMBER, "still-outside").await["reason"], "NotInCast");
    request["moveTo"] = json!({"location":GATE,"arc":WATCH});
    let moved = succeed(&f, SET_CAST, request.clone(), OWNER).await;
    assert_eq!(f.admit(key, MEMBER, "new-cast").await["status"], "admitted");
    let mut stale = edit(&opened, "stale", &[PLAYER]);
    stale["moveTo"] = json!({"arc":WATCH});
    assert_eq!(f.post(SET_CAST, stale, OWNER).await.1["error"], "InvalidSwap");
    catalogue(&f, "retire", true).await;
    let legacy = succeed(&f, SET_CAST, edit(&moved, "legacy", &[PLAYER]), OWNER).await;
    let kept = f.get_scene(key).await;
    assert_eq!(kept["value"]["location"], GATE);
    assert_eq!(kept["value"]["arc"], WATCH);
    let mut clear = edit(&legacy, "leave-arc", &[PLAYER]);
    clear["moveTo"] = json!({"arc":""});
    let cleared = succeed(&f, SET_CAST, clear, OWNER).await;
    let record = f.get_scene(key).await;
    assert_eq!(record["value"]["location"], GATE);
    assert!(record["value"].get("arc").is_none());
    let mut leave = edit(&cleared, "leave-gate", &[PLAYER]);
    leave["moveTo"] = json!({"location":"","arc":WATCH});
    let left = succeed(&f, SET_CAST, leave, OWNER).await;
    let mut return_to_gate = edit(&left, "return", &[MEMBER]);
    return_to_gate["moveTo"] = json!({"location":GATE});
    assert_eq!(f.post(SET_CAST, return_to_gate, OWNER).await.0, StatusCode::BAD_REQUEST);
    f.reopen().await;
    assert_eq!(succeed(&f, SET_CAST, request.clone(), OWNER).await, moved);
    request["moveTo"] = json!({"arc":WATCH});
    assert_eq!(f.post(SET_CAST, request, OWNER).await.0, StatusCode::BAD_REQUEST);
    let current = f.get_scene(key).await;
    assert_eq!(current["cid"], left["cid"]);
    assert!(current["value"].get("location").is_none());
    assert_eq!(current["value"]["arc"], WATCH);
}

/// Host support is not permission. Neither an unspent token nor a durable
/// receipt may let a former Scenes delegate move the scene after revocation.
#[tokio::test]
async fn a_move_and_its_retry_require_current_scene_authority() {
    let f = Fixture::public().await;
    catalogue(&f, "initial", false).await;
    let roster = gm_roles::join(&f).await;
    let opened = turns::open(&f, &[PLAYER]).await;
    let mut request = edit(&opened, "move", &[PLAYER]);
    request["moveTo"] = json!({"location":GATE});
    let controls = f.controls(WORLD, &f.token(STRANGER, WORLD, CONTROLS)).await.1;
    assert_eq!(controls["moveScene"], true);
    assert_eq!(controls["setCast"], false);
    assert_eq!(
        f.post(SET_CAST, request.clone(), STRANGER).await.0,
        StatusCode::FORBIDDEN
    );
    let appointed = succeed(&f, DUTIES, gm_roles::set(&roster, "appoint", &["scenes"]), OWNER).await;
    let moved = succeed(&f, SET_CAST, request.clone(), STRANGER).await;
    let mut next = edit(&moved, "leave", &[PLAYER]);
    next["moveTo"] = json!({"location":""});
    let token = f.token(STRANGER, WORLD, SET_CAST);
    succeed(&f, DUTIES, gm_roles::set(&appointed, "revoke", &[]), OWNER).await;
    assert_eq!(
        f.post_token(SET_CAST, next.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(SET_CAST, request, STRANGER).await.0, StatusCode::FORBIDDEN);
    management::archive(&f).await;
    assert_eq!(f.post(SET_CAST, next, OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        f.get_scene(opened["scene"].as_str().unwrap()).await["cid"],
        moved["cid"]
    );
    let audit = f.audit().await;
    let mut changes = audit.iter().filter(|row| row["action"] == SET_CAST);
    assert_eq!(changes.next().expect("authorized move in audit log")["actor"], STRANGER);
    assert!(changes.next().is_none());
}

/// Reopening a scene to move it would reset the turn and sequence, or give
/// the assigned player permission to speak without their character.
#[tokio::test]
async fn a_move_keeps_the_turn_deadline_roles_and_admitted_posts() {
    let mut f = Fixture::public().await;
    catalogue(&f, "initial", false).await;
    let card = format!("at://{PLAYER}/at.motet.pilot.character/3jzfcijpj2z2a");
    let input = json!({"world":WORLD,"op":"open","title":"Morning","cast":[PLAYER,MEMBER],
        "turnDays":7,"characters":[card]});
    let opened = succeed(&f, OPEN, input, OWNER).await;
    let key = opened["scene"].as_str().unwrap();
    let original = f.admit(key, OWNER, "first").await;
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(turn["current"], PLAYER);
    let mut request = edit(&opened, "move", &[MEMBER, PLAYER]);
    request["moveTo"] = json!({"location":GATE});
    let moved = succeed(&f, SET_CAST, request, OWNER).await;
    f.reopen().await;
    let current = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(current["sceneCid"], moved["cid"]);
    assert_eq!(current["current"], PLAYER);
    assert_eq!(current["dueAt"], turn["dueAt"]);
    assert_eq!(f.admit(key, OWNER, "first").await, original);
    assert_eq!(f.admit(key, PLAYER, "narrate").await["reason"], "InvalidCharacter");
    f.repos.character = Some(card);
    assert_eq!(f.admit(key, PLAYER, "speak").await["seq"], 1);
    assert_eq!(
        succeed(&f, TURN, turns::status(&opened), OWNER).await["current"],
        MEMBER
    );
}

/// Binding requests only to the old scene CID would cancel active loans.
/// Ignoring the CID would revive stale forms when a GM moves the scene back.
#[tokio::test]
async fn only_a_move_without_recasting_keeps_loans_and_roll_requests() {
    let f = Fixture::public().await;
    let (card, record) = character_review::public_card(OWNER);
    let server = character_review::serve_card(&f, OWNER, Arc::new(Mutex::new(record))).await;
    catalogue(&f, "initial", false).await;
    let (opened, assignment) = scene_tools::public_assignment(&f, &card).await;
    let lent = succeed(&f, TOOLS, assignment, OWNER).await;
    let asked = succeed(&f, TOOLS, scene_tools::ask(&lent), OWNER).await;
    let mut request = edit(&opened, "move", &[MEMBER, PLAYER]);
    request["characters"] = json!([]);
    request["moveTo"] = json!({"location":GATE});
    let moved = succeed(&f, SET_CAST, request, OWNER).await;
    let status = scene_tools::status(&opened, PLAYER, false);
    let current = succeed(&f, TOOLS, status.clone(), PLAYER).await;
    assert_eq!(current["sceneCid"], moved["cid"]);
    assert_eq!(current["grants"], lent["grants"]);
    assert_eq!(current["prompts"], asked["prompts"]);
    let mut back = edit(&moved, "return", &[MEMBER, PLAYER]);
    back["moveTo"] = json!({"location":""});
    let returned = succeed(&f, SET_CAST, back, OWNER).await;
    assert_eq!(returned["cid"], opened["cid"]);
    assert_eq!(
        f.post(TOOLS, scene_tools::ask(&asked), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let mut replace = edit(&returned, "replace", &[PLAYER]);
    replace["moveTo"] = json!({"arc":WATCH});
    succeed(&f, SET_CAST, replace, OWNER).await;
    let recast = succeed(&f, TOOLS, status, PLAYER).await;
    assert_eq!(recast["grants"], json!([]));
    assert_eq!(recast["prompts"], json!([]));
    server.abort();
}
