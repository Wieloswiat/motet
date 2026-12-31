use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_characterreview::NSID as REVIEW;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
use motet_lexicons::at_motet_pilot_play_memberaway::NSID as AWAY;
use motet_lexicons::at_motet_pilot_play_membercharacters::NSID as CARDS;
use motet_lexicons::at_motet_pilot_play_membersceneedit::NSID as EDIT;
use motet_lexicons::at_motet_pilot_play_memberturn::NSID as TURN;
use motet_lexicons::at_motet_pilot_play_worldmoderation::NSID as MODERATION;
use motet_rules::Did;
use motet_tenor::{spaces, store::keys};
use serde_json::{Value, json};

use super::{
    ADMIT, CheckCast, GM, MEMBER, OPEN_MEMBERS, OWNER, PLAYER, SCENE, STRANGER, WORLD, gm_roles, management,
    member_characters,
    private_admission::{members_play, personal_pds, submit},
    private_input,
    turns::{self, succeed},
};

fn status(opened: &Value) -> Value {
    json!({"world":WORLD, "scene":opened["scene"], "generation":opened["generation"], "action":"status"})
}

fn change(current: &Value, action: &str, op: &str) -> Value {
    json!({"world":WORLD, "scene":current["scene"], "generation":current["generation"], "action":action,
        "swapRecord":current["sceneCid"], "op":op})
}

fn cast(current: &Value, op: &str, members: &[&str]) -> Value {
    let mut edit = change(current, "set", op);
    let fields = edit.as_object_mut().expect("scene edit fields");
    fields.insert("cast".into(), json!(members));
    fields.insert("retainedRoles".into(), json!([]));
    fields.insert("memberCharacters".into(), json!([]));
    edit
}

/// Reordering must not reset a live player's deadline. Removing that player
/// follows the previous order; sorting or ignoring the edit chooses the wrong successor.
#[tokio::test]
async fn changing_the_private_circle_moves_the_queue_and_rules_without_public_events() {
    let mut f = members_play().await;
    let mut open = private_input("start");
    open["turnDays"] = 3.into();
    let opened = succeed(&f, OPEN_MEMBERS, open, OWNER).await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let initial = succeed(&f, EDIT, status(&opened), OWNER).await;
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    let reorder = cast(&initial, "order", &[PLAYER, MEMBER, OWNER]);
    let next = succeed(&f, EDIT, reorder.clone(), OWNER).await;
    let live = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(live["current"], OWNER);
    assert_eq!(live["dueAt"], turn["dueAt"]);
    assert_eq!(live["sceneCid"], next["sceneCid"]);
    assert_eq!(live["eligible"], json!([PLAYER, MEMBER, OWNER]));
    assert_eq!(
        f.post(TURN, turns::pass(&turn, "stale"), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let passed = succeed(&f, TURN, turns::pass(&live, "next"), OWNER).await;
    assert_eq!(passed["current"], PLAYER);
    let drop_player = cast(&next, "remove", &[OWNER, MEMBER]);
    let reduced = succeed(&f, EDIT, drop_player, OWNER).await;
    f.reopen().await;
    let retry = succeed(&f, EDIT, reorder, OWNER).await;
    assert_eq!(retry["sceneCid"], reduced["sceneCid"]);
    assert_eq!(retry["cast"], json!([OWNER, MEMBER]));
    assert_eq!(
        succeed(&f, TURN, turns::status(&opened), OWNER).await["current"],
        MEMBER
    );
    let key = opened["scene"].as_str().unwrap();
    let check = CheckCast {
        scene: key.into(),
        author: PLAYER,
    };
    assert_eq!(
        f.handle().run(check).await.unwrap().unwrap(),
        Err(super::Refusal::NotInCast)
    );
    assert_eq!(
        f.reader_access(opened["space"].as_str().unwrap(), PLAYER).await.0,
        StatusCode::OK
    );
    assert_eq!(f.public_scene(key).await.1["error"], "RecordNotFound");
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
    turns::remove_player(&f).await;
    let restore = cast(&retry, "restore", &[OWNER, MEMBER, PLAYER]);
    assert_eq!(f.post(EDIT, restore, OWNER).await.0, StatusCode::CONFLICT);
}

/// Losing the GM audit during a save must not leave the Space or rules
/// one transaction ahead of the queue, even after replaying the shard log.
#[tokio::test]
async fn a_failed_audit_cannot_commit_a_partial_cast_change() {
    let mut f = members_play().await;
    let mut open = private_input("start");
    open["turnDays"] = 3.into();
    let opened = succeed(&f, OPEN_MEMBERS, open, OWNER).await;
    let initial = succeed(&f, EDIT, status(&opened), OWNER).await;
    let scene = opened["scene"].as_str().unwrap();
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    f.handle()
        .run(super::MarkAuditSpaceDeleted(Did::new(WORLD)))
        .await
        .unwrap()
        .unwrap();
    let proposed = cast(&initial, "edit", &[OWNER, MEMBER]);
    assert!(!f.post(EDIT, proposed, OWNER).await.0.is_success());
    f.reopen().await;
    let row = spaces::record(f.handle().reader(), &space, SCENE, scene)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(initial["sceneCid"], row.cid);
    for (author, expected) in [(PLAYER, Ok(())), (MEMBER, Err(super::Refusal::NotInCast))] {
        let check = CheckCast {
            scene: scene.into(),
            author,
        };
        assert_eq!(f.handle().run(check).await.unwrap().unwrap(), expected);
    }
}

/// Checking approval only when opening a scene would let an editor assign
/// a pending or retired card, but rechecking existing roles would erase them.
#[tokio::test]
async fn approval_applies_only_to_new_character_assignments() {
    use super::character_review::{enable, review};

    let f = members_play().await;
    let table = enable(&f, true).await;
    let card = member_characters::create(&f, PLAYER, "Kite").await;
    let pending = succeed(&f, REVIEW, review(&table, &card, "request"), PLAYER).await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("start"), OWNER).await;
    let current = succeed(&f, EDIT, status(&opened), OWNER).await;
    let mut assignment = cast(&current, "assign", &[PLAYER, OWNER]);
    assignment["memberCharacters"] = json!([{"id":card["id"],"revision":card["revision"]}]);
    assert_eq!(f.post(EDIT, assignment.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let approved = succeed(&f, REVIEW, review(&pending, &card, "approve"), OWNER).await;
    let assigned = succeed(&f, EDIT, assignment.clone(), OWNER).await;
    succeed(&f, REVIEW, review(&approved, &card, "retire"), PLAYER).await;
    let mut reorder = cast(&assigned, "reorder", &[OWNER, PLAYER]);
    reorder["retainedRoles"] = json!([card["id"]]);
    let kept = succeed(&f, EDIT, reorder, OWNER).await;
    assert_eq!(kept["memberRoles"], assigned["memberRoles"]);
    let removed = succeed(&f, EDIT, cast(&kept, "clear", &[OWNER, PLAYER]), OWNER).await;
    assignment["swapRecord"] = removed["sceneCid"].clone();
    assignment["op"] = "again".into();
    assert_eq!(f.post(EDIT, assignment, OWNER).await.0, StatusCode::CONFLICT);
}

/// Re-evaluating old posts with the latest cast could lose admissions.
/// Reopening by creating a new scene could also reuse an occupied place.
#[tokio::test]
async fn retired_roles_keep_exact_bylines_and_admissions_but_grant_no_new_posts() {
    let f = members_play().await;
    let card = member_characters::create(&f, PLAYER, "Gull").await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("start"), OWNER).await;
    let space: atproto_space::SpaceUri = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let before = succeed(&f, EDIT, status(&opened), OWNER).await;
    let mut assign = cast(&before, "role", &[OWNER, PLAYER]);
    assign["memberCharacters"] = json!([{"id":card["id"],"revision":card["revision"]}]);
    let assigned = succeed(&f, EDIT, assign.clone(), OWNER).await;
    *pds.voice.lock().unwrap() = Some(json!({"register":"in-character","memberCharacter":card["id"]}));
    let post = submit(&pds, "voice");
    let first = succeed(&f, ADMIT, post.clone(), PLAYER).await;
    assert_eq!(first["published"], true);

    let rename = json!({"action":"update", "world":WORLD,"name":"Tern",
        "id":card["id"],"revision":card["revision"],"op":"rename"});
    let renamed = succeed(&f, CARDS, rename, PLAYER).await;
    let mut keep = cast(&assigned, "keep", &[PLAYER, OWNER]);
    keep["retainedRoles"] = json!([card["id"]]);
    for key in ["retainedRoles", "memberCharacters", "cast"] {
        let mut incomplete = keep.clone();
        incomplete.as_object_mut().unwrap().remove(key).unwrap();
        assert_eq!(f.post(EDIT, incomplete, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let retained = succeed(&f, EDIT, keep, OWNER).await;
    assert_eq!(retained["memberRoles"], assigned["memberRoles"]);
    let closed = succeed(&f, EDIT, change(&retained, "close", "pause"), OWNER).await;
    let removed = succeed(&f, EDIT, cast(&closed, "clear", &[OWNER]), OWNER).await;
    assert_eq!(removed["closed"], true);
    assert_eq!(succeed(&f, ADMIT, post.clone(), PLAYER).await, first);
    let mut replace = cast(&removed, "replace", &[OWNER, PLAYER]);
    replace["memberCharacters"] = json!([{"id":card["id"], "revision":renamed["entries"][0]["revision"]}]);
    assert_eq!(f.post(EDIT, replace.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let delete = json!({"action":"delete","world":WORLD,"id":card["id"],
        "revision":renamed["entries"][0]["revision"],"op":"delete"});
    succeed(&f, CARDS, delete, PLAYER).await;
    assert_eq!(f.post(EDIT, replace, OWNER).await.0, StatusCode::CONFLICT);
    let restored = succeed(&f, EDIT, cast(&removed, "return", &[OWNER, PLAYER]), OWNER).await;
    assert_eq!(restored["closed"], true);
    assert_eq!(
        f.post(ADMIT, submit(&pds, "closed"), PLAYER).await.0,
        StatusCode::FORBIDDEN
    );
    let live = succeed(&f, EDIT, change(&restored, "reopen", "resume"), OWNER).await;
    let retried = succeed(&f, EDIT, assign, OWNER).await;
    assert_eq!(retried["memberRoles"], json!([]));
    assert_eq!(retried["sceneCid"], live["sceneCid"]);
    let scene = spaces::record(f.handle().reader(), &space, SCENE, opened["scene"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    let record = atproto_dasl::from_slice_to_json(&scene.value).unwrap();
    assert_eq!(
        record["memberHistory"],
        json!([{"author":PLAYER,"name":"Gull","id":card["id"]}])
    );
    assert_eq!(succeed(&f, ADMIT, post, PLAYER).await, first);
    let denied = succeed(&f, ADMIT, submit(&pds, "retired"), PLAYER).await;
    assert_eq!(denied["reason"], "InvalidCharacter");
    *pds.voice.lock().unwrap() = Some(json!({"register":"in-character"}));
    assert_eq!(succeed(&f, ADMIT, submit(&pds, "narrate"), PLAYER).await["seq"], 1);
    task.abort();
}

/// Removing a writer during a PDS read must affect the decision, not just
/// future reads. Re-adding them must never turn that refusal into a post.
#[tokio::test]
async fn a_held_read_checks_the_live_cast_and_preserves_its_decision() {
    let f = members_play().await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("start"), OWNER).await;
    let (pds, task) = personal_pds(&f, opened["space"].as_str().unwrap().parse().unwrap()).await;
    let initial = succeed(&f, EDIT, status(&opened), OWNER).await;
    pds.block.store(true, Ordering::SeqCst);
    let remove = async {
        tokio::time::timeout(Duration::from_secs(3), pds.started.notified())
            .await
            .expect("read reaches PDS");
        let removed = succeed(&f, EDIT, cast(&initial, "remove", &[OWNER]), OWNER).await;
        pds.proceed.notify_one();
        removed
    };
    let post = submit(&pds, "held");
    let (refused, removed) = tokio::join!(succeed(&f, ADMIT, post.clone(), PLAYER), remove);
    assert_eq!(refused["reason"], "NotInCast");
    succeed(&f, EDIT, cast(&removed, "restore", &[OWNER, PLAYER]), OWNER).await;
    assert_eq!(succeed(&f, ADMIT, post, PLAYER).await, refused);
    assert_eq!(succeed(&f, ADMIT, submit(&pds, "fresh"), PLAYER).await["seq"], 0);
    task.abort();
}

/// Closing must invalidate assignment forms. Reopening must follow the
/// previous circle instead of giving the first newcomer the removed player's turn.
#[tokio::test]
async fn a_closed_scene_can_be_recast_before_posting_and_turns_resume() {
    let f = members_play().await;
    let mut open = private_input("ordered");
    open["cast"] = json!([OWNER, PLAYER, GM]);
    open["turnDays"] = 3.into();
    let opened = succeed(&f, OPEN_MEMBERS, open, OWNER).await;
    let first = succeed(&f, EDIT, status(&opened), OWNER).await;
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    let assigned = succeed(&f, TURN, turns::assign(&turn, "initial", PLAYER), OWNER).await;
    assert_eq!(assigned["current"], PLAYER);
    let closed = succeed(&f, EDIT, change(&first, "close", "pause"), OWNER).await;
    let recast = succeed(&f, EDIT, cast(&closed, "change", &[MEMBER, OWNER, GM]), OWNER).await;
    assert_eq!(recast["closed"], true);
    let early = turns::assign(&assigned, "early", OWNER);
    assert_eq!(f.post(TURN, early, OWNER).await.0, StatusCode::NOT_FOUND);
    let reopened = succeed(&f, EDIT, change(&recast, "reopen", "resume"), OWNER).await;
    let resumed = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(resumed["sceneCid"], reopened["sceneCid"]);
    assert_eq!(resumed["eligible"], json!([MEMBER, OWNER, GM]));
    assert_eq!(resumed["current"], GM);
    let stale = turns::assign(&assigned, "late", OWNER);
    assert_eq!(f.post(TURN, stale, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(succeed(&f, TURN, turns::status(&opened), OWNER).await, resumed);
}

/// Remembering only the first replacement would skip the next original player
/// if that replacement becomes unavailable before the scene reopens.
#[tokio::test]
async fn reopening_after_multiple_recasts_checks_the_old_circle_against_live_eligibility() {
    let mut f = members_play().await;
    gm_roles::join(&f).await;
    let mut open = private_input("start");
    open["turnDays"] = 7.into();
    open["cast"] = json!([PLAYER, MEMBER, STRANGER, OWNER]);
    let opened = succeed(&f, OPEN_MEMBERS, open, OWNER).await;
    let initial = succeed(&f, EDIT, status(&opened), OWNER).await;
    let closed = succeed(&f, EDIT, change(&initial, "close", "pause"), OWNER).await;
    let remove = cast(&closed, "remove", &[MEMBER, STRANGER, OWNER]);
    let reduced = succeed(&f, EDIT, remove, OWNER).await;
    let add = cast(&reduced, "add", &[GM, OWNER, STRANGER, MEMBER]);
    let recast = succeed(&f, EDIT, add, OWNER).await;
    assert_eq!(recast["closed"], true);

    let away = succeed(&f, AWAY, json!({"world":WORLD,"action":"status"}), MEMBER).await;
    let set = json!({"world":WORLD,"action":"set","op":"trip","revision":away["revision"]});
    succeed(&f, AWAY, set, MEMBER).await;
    let list = json!({"world":WORLD,"membersOnly":true,"action":"status"});
    let roster = succeed(&f, MODERATION, list, OWNER).await;
    let stop = json!({"world":WORLD,"membersOnly":true,"action":"suspend","member":STRANGER,
        "revision":roster["members"][0]["revision"],"op":"stop"});
    succeed(&f, MODERATION, stop, OWNER).await;
    f.reopen().await;

    succeed(&f, EDIT, change(&recast, "reopen", "resume"), OWNER).await;
    let resumed = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(resumed["eligible"], json!([GM, OWNER]));
    assert_eq!(resumed["current"], OWNER);
    assert_eq!(resumed["days"], 7);
    let next = succeed(&f, TURN, turns::pass(&resumed, "next"), OWNER).await;
    assert_eq!(next["current"], GM);
}

/// A stale form can otherwise overwrite an intervening close/reopen cycle,
/// and a status token can be spent twice by changing its body to a write.
#[tokio::test]
async fn a_restored_scene_is_not_the_previous_revision_or_a_new_authorization() {
    let f = members_play().await;
    let mut open = private_input("start");
    open["turnDays"] = 7.into();
    let opened = succeed(&f, OPEN_MEMBERS, open, OWNER).await;
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    let token = f.token(OWNER, WORLD, EDIT);
    let (code, first) = f.post_token(EDIT, status(&opened), &token).await;
    assert_eq!(code, StatusCode::OK, "{first}");
    let close = change(&first, "close", "pause");
    assert_eq!(f.post_token(EDIT, close.clone(), &token).await.0, StatusCode::FORBIDDEN);
    let expired = f.token_at(OWNER, WORLD, EDIT, 1);
    assert_eq!(
        f.post_token(EDIT, close.clone(), &expired).await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut wrong = close.clone();
    wrong["generation"] = "3jzfcijpj2z2a".into();
    assert_eq!(f.post(EDIT, wrong, OWNER).await.0, StatusCode::FORBIDDEN);
    let closed = succeed(&f, EDIT, close.clone(), OWNER).await;
    let reopened = succeed(&f, EDIT, change(&closed, "reopen", "resume"), OWNER).await;
    assert_ne!(first["sceneCid"], reopened["sceneCid"]);
    let resumed = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(resumed["sceneCid"], reopened["sceneCid"]);
    assert_eq!(resumed["current"], turn["current"]);
    assert_eq!(resumed["dueAt"], turn["dueAt"]);
    for edit in [change(&first, "close", "stale"), change(&reopened, "close", "pause")] {
        assert_eq!(f.post(EDIT, edit, OWNER).await.0, StatusCode::CONFLICT);
    }
    management::archive(&f).await;
    assert_eq!(
        f.post(EDIT, change(&reopened, "close", "new"), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let retry = succeed(&f, EDIT, close.clone(), OWNER).await;
    assert_eq!(retry["archived"], true);
    assert_eq!(retry["closed"], false);
    turns::restrict_clients(&f, opened["space"].as_str().unwrap()).await;
    assert_eq!(f.post(EDIT, close, OWNER).await.0, StatusCode::FORBIDDEN);
}

/// A previous appointment or legacy GM role must not authorize a retry.
/// Checking only the saved receipt would disclose the current private cast.
#[tokio::test]
async fn revoking_scene_duties_also_revokes_retries() {
    let f = members_play().await;
    let current = gm_roles::join(&f).await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("start"), OWNER).await;
    let read = status(&opened);
    for member in [GM, STRANGER] {
        assert_eq!(f.post(EDIT, read.clone(), member).await.0, StatusCode::FORBIDDEN);
    }
    let appointed = succeed(&f, DUTIES, gm_roles::set(&current, "appoint", &["scenes"]), OWNER).await;
    let first = succeed(&f, EDIT, read, STRANGER).await;
    let request = cast(&first, "manage", &[OWNER, STRANGER]);
    succeed(&f, EDIT, request.clone(), STRANGER).await;
    succeed(&f, DUTIES, gm_roles::set(&appointed, "revoke", &[]), OWNER).await;
    let (status, response) = f.post(EDIT, request, STRANGER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(response.get("cast").is_none());
    let audit = f.audit().await;
    let edit = audit.iter().find(|row| row["action"] == EDIT).unwrap();
    assert_eq!(edit["actor"], STRANGER);
    assert_eq!(edit["subject"], format!("at://{WORLD}"));
}
