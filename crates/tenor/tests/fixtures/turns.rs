use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use chrono::{DateTime, TimeDelta, Utc};
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_memberaway::NSID as MEMBER_AWAY;
use motet_lexicons::at_motet_pilot_play_memberoverview::NSID as OVERVIEW;
use motet_lexicons::at_motet_pilot_play_memberturn::NSID as MEMBER_TURN;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use motet_rules::Did;
use motet_rules::world::Command;
use motet_tenor::shard::{Entry, Mutation, Write};
use motet_tenor::spaces::{self, ProfileInput, SpaceWrite};
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    ADMIT, CLOSE, CONTROLS, Fixture, GM, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SCENE, SET_CAST, STRANGER, WORLD,
    WRITE_MEMBERSHIP, away, cutoff, invited, management, membership,
    private_admission::{members_play, personal_pds, submit},
    private_input, write,
};

pub(super) async fn succeed(f: &Fixture, method: &str, body: Value, actor: &str) -> Value {
    let (status, response) = f.post(method, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{method}: {response}");
    response
}

pub(super) async fn open(f: &Fixture, cast: &[&str]) -> Value {
    let input = json!({"world":WORLD, "op":"open", "title":"Crossing", "cast":cast, "turnDays":7});
    succeed(f, OPEN, input, OWNER).await
}

pub(super) fn status(scene: &Value) -> Value {
    json!({"world":WORLD, "scene":scene["scene"], "action":"status"})
}

pub(super) fn pass(turn: &Value, op: &str) -> Value {
    json!({"world":WORLD, "scene":turn["scene"], "action":"pass", "op":op,
        "revision":turn["revision"], "swapRecord":turn["sceneCid"]})
}

pub(super) fn assign(turn: &Value, op: &str, target: &str) -> Value {
    json!({"world":WORLD, "scene":turn["scene"], "action":"assign", "op":op, "target":target,
        "revision":turn["revision"], "swapRecord":turn["sceneCid"]})
}

async fn forbidden(f: &Fixture, input: Value, actor: &str) {
    let (code, response) = f.post(TURN, input, actor).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(response.get("error").and_then(Value::as_str), Some("Forbidden"));
    assert_no_turn_fields(&response);
}

fn assert_no_turn_fields(body: &Value) {
    for key in ["current", "eligible", "dueAt", "revision"] {
        assert!(body.get(key).is_none(), "unexpected {key}");
    }
}

/// The same person can be up again under the same signed CID. Checking only
/// those two facts could let a stale tab pass twice after a full rotation.
#[tokio::test]
async fn passes_follow_signed_order_and_stale_tabs_cannot_pass_after_wraparound() {
    let mut f = Fixture::public().await;
    let start = Utc::now().timestamp();
    let opened = open(&f, &[PLAYER, MEMBER]).await;
    let key = opened["scene"].as_str().unwrap();
    let record = f.get_scene(key).await;
    assert_eq!(record["value"]["cast"], json!([OWNER, PLAYER, MEMBER]));
    assert_eq!(record["value"]["turnDays"], 7);
    assert_no_turn_fields(&record["value"]);
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let first = succeed(&f, TURN, status(&opened), OWNER).await;
    assert!(first.get("actor").is_none());
    assert_eq!(first["sceneCid"], opened["cid"]);
    assert_eq!(first["current"], OWNER);
    assert_eq!(first["canPass"], true);
    let due = DateTime::parse_from_rfc3339(first["dueAt"].as_str().unwrap()).unwrap();
    assert!((start..=Utc::now().timestamp()).contains(&(due - TimeDelta::days(7)).timestamp()));
    let request = pass(&first, "first");
    forbidden(&f, request.clone(), PLAYER).await;
    let second = succeed(&f, TURN, request.clone(), OWNER).await;
    assert_eq!(second["current"], PLAYER);
    assert_eq!(second["canPass"], false);
    let third = succeed(&f, TURN, pass(&second, "second"), PLAYER).await;
    assert_eq!(third["current"], MEMBER);
    succeed(&f, TURN, pass(&third, "third"), MEMBER).await;
    let wrapped = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(wrapped["current"], OWNER);
    assert_ne!(wrapped["revision"], first["revision"]);

    f.reopen().await;
    assert_eq!(succeed(&f, TURN, request, OWNER).await, wrapped);
    for conflict in [pass(&first, "stale"), pass(&wrapped, "first")] {
        assert_eq!(f.post(TURN, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(succeed(&f, TURN, status(&opened), OWNER).await, wrapped);
    let audits = f.audit().await;
    for player in [OWNER, PLAYER, MEMBER] {
        let passes = audits.iter().filter(|a| a["action"] == TURN && a["actor"] == player);
        assert_eq!(passes.count(), 1, "a retry must not duplicate a pass");
    }
    assert_eq!(f.get_scene(key).await, record);
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
}

/// Accepting a partial change or a token for the wrong method or World
/// would let an unconfirmed override win the race with a real decision.
#[tokio::test]
async fn only_one_fully_authorized_assignment_can_commit_per_revision() {
    let f = Fixture::public().await;
    let opened = open(&f, &[PLAYER, MEMBER]).await;
    let first = succeed(&f, TURN, status(&opened), OWNER).await;
    let request = assign(&first, "owner", PLAYER);
    let wrong = f.token(OWNER, STRANGER, TURN);
    assert_eq!(
        f.post_token(TURN, request.clone(), &wrong).await.0,
        StatusCode::FORBIDDEN
    );
    let wrong = f.token(OWNER, WORLD, SET_CAST);
    assert_eq!(
        f.post_token(TURN, request.clone(), &wrong).await.0,
        StatusCode::UNAUTHORIZED
    );
    for required in ["op", "revision", "swapRecord", "target"] {
        let mut bad = request.clone();
        bad.as_object_mut().unwrap().remove(required).unwrap();
        assert_eq!(f.post(TURN, bad, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let other = assign(&first, "gm", MEMBER);
    let (a, b) = tokio::join!(f.post(TURN, request, OWNER), f.post(TURN, other, GM));
    let (winner, loser, target) = if a.0 == StatusCode::OK {
        (a, b, PLAYER)
    } else {
        (b, a, MEMBER)
    };
    assert_eq!(winner.0, StatusCode::OK);
    assert_eq!(loser.0, StatusCode::CONFLICT);
    assert_eq!(loser.1["error"], "Conflict");
    let latest = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(latest["current"], target);
    assert_eq!(latest["revision"], winner.1["revision"]);
}

/// A role alone, a grant alone or an earlier successful assignment cannot
/// authorize a new override or retrieve a receipt after revocation.
#[tokio::test]
async fn overrides_and_retries_require_current_gm_authority() {
    let f = Fixture::public().await;
    let opened = open(&f, &[PLAYER, MEMBER]).await;
    let read = status(&opened);
    let token = f.token(GM, WORLD, TURN);
    let (code, first) = f.post_token(TURN, read.clone(), &token).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(first["canAssign"], true);
    assert_eq!(first["eligible"], json!([OWNER, PLAYER, MEMBER]));
    let request = assign(&first, "override", MEMBER);
    assert_eq!(
        f.post_token(TURN, request.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    forbidden(&f, read.clone(), STRANGER).await;
    forbidden(&f, request.clone(), STRANGER).await;
    forbidden(&f, request.clone(), PLAYER).await;
    let outside = assign(&first, "outside", GM);
    assert_eq!(f.post(TURN, outside, OWNER).await.0, StatusCode::CONFLICT);
    let assigned = succeed(&f, TURN, request.clone(), GM).await;
    assert_eq!(assigned["current"], MEMBER);
    let member = succeed(&f, TURN, read.clone(), MEMBER).await;
    assert_eq!(member["canPass"], true);
    assert!(member.get("eligible").is_none());

    let pending = f.token(GM, WORLD, TURN);
    let scopes = json!({"grants":[{"role":"player","assignable":[],"scopes":[format!("rpc:{SET_CAST}")]}]});
    let mut revoke = write("group.opensocial.permissions", "self", &scopes);
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;
    assert_eq!(f.post_token(TURN, request, &pending).await.0, StatusCode::FORBIDDEN);
    for actor in [GM, PLAYER] {
        let current = succeed(&f, TURN, read.clone(), actor).await;
        assert_eq!(current["canAssign"], false);
        assert!(current.get("eligible").is_none());
        forbidden(&f, assign(&current, "again", PLAYER), actor).await;
    }
}

/// A GM can hold the cast grant through a second role. Checking only the GM
/// role misses it; trusting stale membership or a different audience keeps it.
#[tokio::test]
async fn assignment_uses_the_union_of_live_roles_for_this_world() {
    let f = Fixture::public().await;
    let opened = open(&f, &[MEMBER]).await;
    let mut roles = write(WRITE_MEMBERSHIP, GM, &membership(GM, &["gm", "player"]));
    roles.action = OpAction::Update;
    let scopes = json!({"grants":[
        {"role":"gm","assignable":[],"scopes":[format!("rpc:{SET_CAST}?aud={STRANGER}")]},
        {"role":"player","assignable":[],"scopes":[format!("rpc:{SET_CAST}?aud={WORLD}")]}
    ]});
    let mut grants = write("group.opensocial.permissions", "self", &scopes);
    grants.action = OpAction::Update;
    f.admin(vec![roles, grants]).await;
    let turn = succeed(&f, TURN, status(&opened), GM).await;
    let request = assign(&turn, "override", MEMBER);
    forbidden(&f, request.clone(), PLAYER).await;
    assert_eq!(succeed(&f, TURN, request.clone(), GM).await["current"], MEMBER);
    f.admin(vec![SpaceWrite {
        action: OpAction::Delete,
        collection: "group.opensocial.role".into(),
        rkey: "player".into(),
        value: None,
        swap: None,
    }])
    .await;
    forbidden(&f, request, GM).await;
    assert_eq!(succeed(&f, TURN, status(&opened), GM).await["canAssign"], false);
}

/// Loading every historical Space to check a group RPC would let one
/// unreadable, unrelated inventory entry break both turn reads and writes.
#[tokio::test]
async fn unrelated_space_history_cannot_block_a_turn_override() {
    let f = Fixture::public().await;
    let opened = open(&f, &[PLAYER]).await;
    let space = format!("at:space/{WORLD}/at.example.board/history").parse().unwrap();
    f.handle()
        .submit(Entry::Write(Write {
            mutations: vec![Mutation {
                key: keys::space_info(&space).into(),
                value: Some("unreadable".into()),
            }],
            events: Vec::new(),
        }))
        .await
        .unwrap()
        .unwrap();
    let turn = succeed(&f, TURN, status(&opened), GM).await;
    let next = succeed(&f, TURN, assign(&turn, "override", PLAYER), GM).await;
    assert_eq!(next["current"], PLAYER);
}

pub(super) async fn remove_player(f: &Fixture) {
    f.admin(vec![SpaceWrite {
        action: OpAction::Delete,
        collection: WRITE_MEMBERSHIP.into(),
        rkey: PLAYER.into(),
        value: None,
        swap: None,
    }])
    .await;
}

/// Trusting the signed array alone would suggest a suspended or departed
/// player, or let an old pass receipt disclose the current turn to them.
#[tokio::test]
async fn current_eligibility_limits_the_signed_cast_even_after_restart() {
    let mut f = Fixture::public().await;
    let opened = open(&f, &[PLAYER, MEMBER, OWNER]).await;
    let first = succeed(&f, TURN, status(&opened), PLAYER).await;
    assert_eq!(first["current"], PLAYER);
    let request = pass(&first, "pass");
    let next = succeed(&f, TURN, request.clone(), PLAYER).await;
    assert_eq!(next["current"], MEMBER);
    let suspend = Command::Suspend {
        member: Did::new(MEMBER),
    };
    cutoff::raw(f.handle(), "suspend", suspend).await.unwrap();
    remove_player(&f).await;
    f.reopen().await;
    forbidden(&f, request, PLAYER).await;
    forbidden(&f, status(&opened), PLAYER).await;
    let live = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(live["current"], OWNER);
    assert_eq!(live["eligible"], json!([OWNER]));
    for (op, target) in [("suspended", MEMBER), ("departed", PLAYER)] {
        assert_eq!(
            f.post(TURN, assign(&live, op, target), OWNER).await.0,
            StatusCode::CONFLICT
        );
    }
}

/// Advancing by index alone can strand the turn on an absent player, or
/// invent a deadline when the entire cast is away.
#[tokio::test]
async fn away_skips_absent_players_and_resumes_a_paused_scene_on_return() {
    let mut f = Fixture::public().await;
    let opened = open(&f, &[PLAYER, MEMBER]).await;
    let first = succeed(&f, TURN, status(&opened), OWNER).await;
    away::change(&f, PLAYER, "set", "leave").await;
    let live = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(live["dueAt"], first["dueAt"]);
    assert_eq!(live["eligible"], json!([OWNER, MEMBER]));
    let absent = assign(&live, "absent", PLAYER);
    assert_eq!(f.post(TURN, absent, OWNER).await.0, StatusCode::CONFLICT);
    let next = succeed(&f, TURN, pass(&live, "pass"), OWNER).await;
    assert_eq!(next["current"], MEMBER);
    away::change(&f, OWNER, "set", "leave").await;
    away::change(&f, MEMBER, "set", "leave").await;
    let paused = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(paused["days"], 7);
    assert_eq!(paused["canPass"], false);
    assert!(paused.get("current").is_none() && paused.get("dueAt").is_none());
    f.reopen().await;
    assert_eq!(succeed(&f, TURN, status(&opened), OWNER).await, paused);
    away::change(&f, PLAYER, "clear", "return").await;
    let resumed = succeed(&f, TURN, status(&opened), PLAYER).await;
    assert_eq!(resumed["current"], PLAYER);
    assert_eq!(resumed["canPass"], true);
    assert!(resumed["dueAt"].is_string());
}

/// Editing a set must not sort the surviving players or reset their clock.
/// Removing the current player should continue at their successor, not index zero.
#[tokio::test]
async fn cast_edits_keep_survivors_in_order_and_closure_retires_the_turn() {
    let mut f = Fixture::public().await;
    let opened = open(&f, &[PLAYER, OWNER]).await;
    let key = opened["scene"].as_str().unwrap();
    let first = succeed(&f, TURN, status(&opened), OWNER).await;
    let edit = json!({"world":WORLD,"scene":key,"op":"add","swapRecord":opened["cid"],"cast":[MEMBER, GM, PLAYER]});
    let added = succeed(&f, SET_CAST, edit, OWNER).await;
    let signed = f.get_scene(key).await;
    assert_eq!(signed["value"]["cast"], json!([PLAYER, OWNER, GM, MEMBER]));
    let live = succeed(&f, TURN, status(&opened), PLAYER).await;
    assert_eq!(live["current"], PLAYER);
    assert_eq!(live["dueAt"], first["dueAt"]);
    assert_eq!(live["sceneCid"], added["cid"]);
    let mut stale = pass(&live, "stale");
    stale["swapRecord"] = opened["cid"].clone();
    assert_eq!(f.post(TURN, stale, PLAYER).await.0, StatusCode::CONFLICT);
    let second = succeed(&f, TURN, pass(&live, "pass"), PLAYER).await;
    assert_eq!(second["current"], OWNER);
    let request = pass(&second, "next");
    let third = succeed(&f, TURN, request.clone(), OWNER).await;
    assert_eq!(third["current"], GM);
    let edit = json!({"world":WORLD,"scene":key,"op":"drop","swapRecord":added["cid"],"cast":[MEMBER, PLAYER]});
    let removed = succeed(&f, SET_CAST, edit, OWNER).await;
    let after = succeed(&f, TURN, status(&opened), OWNER).await;
    assert_eq!(after["current"], MEMBER);
    assert_eq!(after["eligible"], json!([PLAYER, OWNER, MEMBER]));

    let close = json!({"world":WORLD,"scene":key,"op":"close","swapRecord":removed["cid"]});
    succeed(&f, CLOSE, close, OWNER).await;
    f.reopen().await;
    for input in [status(&opened), request, assign(&after, "late", PLAYER)] {
        assert_eq!(f.post(TURN, input, OWNER).await.0, StatusCode::NOT_FOUND);
    }
}

/// Silently ignoring an invalid order would open a different scene and
/// consume the operation key. A valid Free scene must have no live queue.
#[tokio::test]
async fn invalid_turn_settings_do_not_consume_the_opening_or_enable_free_turns() {
    let f = Fixture::public().await;
    let free = json!({"world":WORLD,"op":"open","title":"Crossing","cast":[PLAYER]});
    for days in [json!(6), json!(null), json!("7")] {
        let mut bad = free.clone();
        bad["turnDays"] = days;
        assert_eq!(f.post(OPEN, bad, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let mut duplicate = free.clone();
    duplicate["turnDays"] = 3.into();
    duplicate["cast"] = json!([PLAYER, PLAYER]);
    assert_eq!(f.post(OPEN, duplicate, OWNER).await.0, StatusCode::BAD_REQUEST);
    let opened = succeed(&f, OPEN, free, OWNER).await;
    let turn = succeed(&f, TURN, status(&opened), OWNER).await;
    for key in ["days", "eligible", "current", "dueAt"] {
        assert!(turn.get(key).is_none());
    }
    assert_eq!(turn["canPass"], false);
    assert_eq!(turn["canAssign"], false);
    for input in [pass(&turn, "pass"), assign(&turn, "assign", PLAYER)] {
        forbidden(&f, input, OWNER).await;
    }
    assert_eq!(succeed(&f, TURN, status(&opened), OWNER).await, turn);
}

/// Looking up a receipt or public record before checking the audience could
/// disclose a previous turn even after the owner has frozen public play.
#[tokio::test]
async fn private_and_closing_worlds_refuse_even_owner_public_turn_reads_and_retries() {
    let mut private = Fixture::with_scene_policy(true).await;
    invited::invited(&mut private).await;
    let mut ordered = private_input("private");
    ordered["turnDays"] = 14.into();
    let opened = succeed(&private, OPEN_MEMBERS, ordered, OWNER).await;
    let turn = succeed(&private, MEMBER_TURN, status(&opened), OWNER).await;
    assert_eq!(turn["days"], 14);
    let request = pass(&turn, "pass");
    succeed(&private, MEMBER_TURN, request.clone(), OWNER).await;
    forbidden(&private, request, OWNER).await;
    forbidden(&private, status(&opened), OWNER).await;

    let mut f = Fixture::public().await;
    let public = open(&f, &[PLAYER]).await;
    let before = succeed(&f, TURN, status(&public), OWNER).await;
    let request = pass(&before, "first");
    let next = succeed(&f, TURN, request.clone(), OWNER).await;
    cutoff::owner_start(&f, "freeze").await;
    f.reopen().await;
    for input in [status(&public), request, assign(&next, "late", OWNER)] {
        forbidden(&f, input, OWNER).await;
    }
}

/// Creation alone must not accept a schedule the host cannot run. A malformed
/// order must not consume the opening key or silently create a free scene.
#[tokio::test]
async fn only_enabled_hosts_open_ordered_private_scenes_and_free_scenes_stay_free() {
    let mut f = Fixture::with_hosting(true, ProfileInput::default(), true).await;
    let free = private_input("open");
    let mut ordered = free.clone();
    ordered["turnDays"] = 7.into();
    let (_, controls) = f.controls(WORLD, &f.token(OWNER, WORLD, CONTROLS)).await;
    assert!(controls.get("memberOrderedTurns").is_none());
    assert_eq!(
        f.post(OPEN_MEMBERS, ordered.clone(), OWNER).await.0,
        StatusCode::BAD_REQUEST
    );
    f.members_play = true;
    let (_, controls) = f.controls(WORLD, &f.token(OWNER, WORLD, CONTROLS)).await;
    assert_eq!(controls["memberOrderedTurns"], true);
    for days in [json!(6), json!(null), json!("7")] {
        let mut bad = free.clone();
        bad["turnDays"] = days;
        assert_eq!(f.post(OPEN_MEMBERS, bad, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let mut duplicate = ordered.clone();
    duplicate["cast"] = json!([PLAYER, PLAYER]);
    assert_eq!(f.post(OPEN_MEMBERS, duplicate, OWNER).await.0, StatusCode::BAD_REQUEST);
    let opened = succeed(&f, OPEN_MEMBERS, free, OWNER).await;
    assert_eq!(f.post(OPEN_MEMBERS, ordered, OWNER).await.0, StatusCode::BAD_REQUEST);
    let turn = succeed(&f, MEMBER_TURN, status(&opened), OWNER).await;
    assert_eq!(turn["sceneCid"], opened["cid"]);
    assert_eq!(turn["canPass"], false);
    assert_eq!(turn["canAssign"], false);
    assert!(turn.get("days").is_none() && turn.get("current").is_none());
    let edit = assign(&turn, "force", PLAYER);
    assert_eq!(f.post(MEMBER_TURN, edit, OWNER).await.0, StatusCode::FORBIDDEN);
}

/// A public profile allows private Free scenes, not an unreadable turn queue.
/// Only current readers may distinguish a missing feature from lost access.
#[tokio::test]
async fn a_public_profile_allows_only_free_members_scenes() {
    let profile = ProfileInput {
        public: true,
        ..ProfileInput::default()
    };
    let mut f = Fixture::with_hosting(true, profile, true).await;
    f.members_play = true;
    let mut ordered = private_input("mixed");
    ordered["turnDays"] = 7.into();
    assert_eq!(f.post(OPEN_MEMBERS, ordered, OWNER).await.0, StatusCode::FORBIDDEN);
    let opened = succeed(&f, OPEN_MEMBERS, private_input("mixed"), OWNER).await;
    let read = status(&opened);
    let overview = json!({"world":WORLD});
    for (method, body) in [(OVERVIEW, &overview), (MEMBER_TURN, &read)] {
        let token = f.token(PLAYER, WORLD, method);
        let (code, reply) = f.post_token(method, body.clone(), &token).await;
        assert_eq!(code, StatusCode::NOT_IMPLEMENTED, "{reply}");
        assert_eq!(reply["error"], "NotSupported");
        assert!(reply.get("details").is_none());
        assert_no_turn_fields(&reply);
        assert_eq!(
            f.post_token(method, body.clone(), &token).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let edit = json!({"world":WORLD, "scene":opened["scene"], "action":"pass", "op":"pass",
        "revision":"stale", "swapRecord":opened["cid"]});
    assert_eq!(f.post(MEMBER_TURN, edit, PLAYER).await.0, StatusCode::FORBIDDEN);
    let get = json!({"world":WORLD,"action":"get"});
    assert_eq!(f.post(MANAGE, get, OWNER).await.0, StatusCode::FORBIDDEN);

    remove_player(&f).await;
    assert_eq!(f.post(OVERVIEW, overview, PLAYER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(MEMBER_TURN, read.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    restrict_clients(&f, opened["space"].as_str().unwrap()).await;
    assert_eq!(f.post(MEMBER_TURN, read, OWNER).await.0, StatusCode::FORBIDDEN);
}

fn ordered_members() -> Value {
    let mut input = private_input("private");
    let fields = input.as_object_mut().expect("scene fields");
    fields.insert("turnDays".into(), 3.into());
    fields.insert("cast".into(), json!([PLAYER, MEMBER, OWNER]));
    input
}

/// The private record supplies the order, not a sorted membership set. Neither
/// restarting nor reusing an opening or pass receipt can reset a later turn.
#[tokio::test]
async fn private_turns_follow_the_space_order_and_recheck_access_on_every_retry() {
    let mut f = members_play().await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let opened = succeed(&f, OPEN_MEMBERS, ordered_members(), OWNER).await;
    let scene = opened["scene"].as_str().unwrap();
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let row = spaces::record(f.handle().reader(), &space, SCENE, scene)
        .await
        .unwrap()
        .unwrap();
    let record = atproto_dasl::from_slice_to_json(&row.value).unwrap();
    assert_eq!(record["cast"], json!([PLAYER, MEMBER, OWNER]));
    assert_eq!(record["turnDays"], 3);
    assert_no_turn_fields(&record);
    let read = status(&opened);
    let token = f.token(PLAYER, WORLD, MEMBER_TURN);
    let (code, first) = f.post_token(MEMBER_TURN, read.clone(), &token).await;
    assert_eq!(code, StatusCode::OK, "{first}");
    assert_eq!(first["sceneCid"], row.cid);
    assert_eq!(first["current"], PLAYER);
    assert_eq!(first["canPass"], true);
    assert!(first.get("eligible").is_none());
    let request = pass(&first, "private-pass-key");
    assert_eq!(
        f.post_token(MEMBER_TURN, request.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.post(MEMBER_TURN, request.clone(), OWNER).await.0,
        StatusCode::FORBIDDEN
    );
    let next = succeed(&f, MEMBER_TURN, request.clone(), PLAYER).await;
    assert_eq!(next["current"], MEMBER);
    let edit = assign(&next, "override", PLAYER);
    assert_eq!(f.post(MEMBER_TURN, edit.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let assigned = succeed(&f, MEMBER_TURN, edit.clone(), OWNER).await;
    assert_eq!(assigned["current"], PLAYER);
    assert_eq!(assigned["actor"], OWNER);
    assert_eq!(assigned["eligible"], record["cast"]);
    f.reopen().await;
    assert_eq!(succeed(&f, OPEN_MEMBERS, ordered_members(), OWNER).await, opened);
    let retry = succeed(&f, MEMBER_TURN, request.clone(), PLAYER).await;
    assert_eq!(retry["actor"], PLAYER);
    assert_eq!(retry["revision"], assigned["revision"]);
    assert_eq!(retry["current"], PLAYER);
    assert_eq!(
        f.post(MEMBER_TURN, pass(&first, "stale"), PLAYER).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        f.post(MEMBER_TURN, pass(&retry, "private-pass-key"), PLAYER).await.0,
        StatusCode::CONFLICT
    );
    away::assert_sealed(&f, &["private-pass-key", retry["dueAt"].as_str().unwrap()]).await;
    remove_player(&f).await;
    for input in [read, request] {
        let (code, reply) = f.post(MEMBER_TURN, input, PLAYER).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert_no_turn_fields(&reply);
    }
    let live = succeed(&f, MEMBER_TURN, edit, OWNER).await;
    assert_eq!(live["current"], MEMBER);
    assert_eq!(live["eligible"], json!([MEMBER, OWNER]));
    assert_eq!(f.public_scene(scene).await.1["error"], "RecordNotFound");
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
}

/// Reading an old assignment must not undo an absence. An archive freezes
/// the clock and rejects a fresh pass, even with a still-current revision.
#[tokio::test]
async fn private_turns_skip_away_players_and_freeze_on_archive() {
    let f = members_play().await;
    let opened = succeed(&f, OPEN_MEMBERS, ordered_members(), OWNER).await;
    let first = succeed(&f, MEMBER_TURN, status(&opened), OWNER).await;
    let away = succeed(&f, MEMBER_AWAY, json!({"world":WORLD,"action":"status"}), PLAYER).await;
    let set = json!({"world":WORLD,"action":"set","op":"trip","revision":away["revision"]});
    succeed(&f, MEMBER_AWAY, set, PLAYER).await;
    let live = succeed(&f, MEMBER_TURN, status(&opened), OWNER).await;
    assert_eq!(live["current"], MEMBER);
    assert_ne!(live["revision"], first["revision"]);
    assert_eq!(live["eligible"], json!([MEMBER, OWNER]));
    let edit = assign(&live, "away", PLAYER);
    assert_eq!(f.post(MEMBER_TURN, edit, OWNER).await.0, StatusCode::CONFLICT);
    let edit = assign(&live, "owner", OWNER);
    let before = succeed(&f, MEMBER_TURN, edit.clone(), OWNER).await;
    let archived = management::archive(&f).await;
    let frozen = succeed(&f, MEMBER_TURN, edit, OWNER).await;
    assert_eq!(frozen["archived"], true);
    assert_eq!(frozen["canAssign"], false);
    assert_eq!(frozen["canPass"], false);
    assert_eq!(frozen["dueAt"], before["dueAt"]);
    let request = pass(&before, "pass");
    assert_eq!(
        f.post(MEMBER_TURN, request.clone(), OWNER).await.0,
        StatusCode::CONFLICT
    );
    management::reopen(&f, &archived).await;
    assert_eq!(succeed(&f, MEMBER_TURN, status(&opened), OWNER).await, before);
    assert_eq!(succeed(&f, MEMBER_TURN, request, OWNER).await["current"], MEMBER);
}

/// A scene can remain readable when the member directory grant is lost.
/// Neither a past pass nor the scene grant alone should now reveal the turn.
#[tokio::test]
async fn private_turns_require_both_roster_and_scene_access() {
    let f = members_play().await;
    let opened = succeed(&f, OPEN_MEMBERS, ordered_members(), OWNER).await;
    let read = status(&opened);
    let current = succeed(&f, MEMBER_TURN, read.clone(), PLAYER).await;
    let edit = pass(&current, "pass");
    succeed(&f, MEMBER_TURN, edit.clone(), PLAYER).await;
    let grants = json!({"public":false,"grants":[
        {"role":"owner","scopes":["space:group.opensocial.members?skey=self&collection=*&action=read"]}
    ]});
    let mut change = write("group.opensocial.access", "self", &grants);
    change.action = OpAction::Update;
    f.admin(vec![change]).await;
    let space = opened["space"].as_str().unwrap();
    assert_eq!(f.reader_access(space, PLAYER).await.0, StatusCode::OK);
    for input in [read.clone(), edit] {
        assert_eq!(f.post(MEMBER_TURN, input, PLAYER).await.0, StatusCode::FORBIDDEN);
    }
    let next = succeed(&f, MEMBER_TURN, read.clone(), OWNER).await;
    assert_eq!(next["eligible"], json!([OWNER]));
    assert_eq!(next["current"], OWNER);
    restrict_clients(&f, space).await;
    assert_eq!(f.post(MEMBER_TURN, read, OWNER).await.0, StatusCode::FORBIDDEN);
}

pub(super) async fn restrict_clients(f: &Fixture, space: &str) {
    let space = space.parse().expect("private Space URI");
    let mut info = spaces::info(f.handle().reader(), &space)
        .await
        .expect("read scene access policy");
    info.allowed_clients = Some(vec!["https://client.test".into()]);
    replace_row(f, keys::space_info(&space), &info).await;
}

async fn replace_row(f: &Fixture, key: Vec<u8>, value: &(impl serde::Serialize + Sync)) {
    f.handle()
        .submit(Entry::Write(Write {
            mutations: vec![Mutation {
                key: key.into(),
                value: Some(serde_json::to_vec(value).expect("serialize the replacement row").into()),
            }],
            events: Vec::new(),
        }))
        .await
        .expect("shard accepts the replacement")
        .expect("replacement committed");
}

/// A partial restore could pair a healthy queue with different scene bytes.
/// A retry must compare the live Space CID, not just its old receipt and queue.
#[tokio::test]
async fn a_private_turn_cannot_follow_a_different_scene_version() {
    let f = members_play().await;
    let opened = succeed(&f, OPEN_MEMBERS, ordered_members(), OWNER).await;
    let read = status(&opened);
    let current = succeed(&f, MEMBER_TURN, read.clone(), PLAYER).await;
    let edit = pass(&current, "pass");
    succeed(&f, MEMBER_TURN, edit.clone(), PLAYER).await;
    let scene = opened["scene"].as_str().unwrap();
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let mut row = spaces::record(f.handle().reader(), &space, SCENE, scene)
        .await
        .unwrap()
        .unwrap();
    let mut record = atproto_dasl::from_slice_to_json(&row.value).unwrap();
    for days in [Some(14), None] {
        if let Some(days) = days {
            record["turnDays"] = days.into();
        } else {
            record.as_object_mut().unwrap().remove("turnDays").unwrap();
        }
        row.value = motet_tenor::repo::record_from_json(&record).unwrap().to_vec();
        row.cid = atproto_dasl::cid::compute_cid(&row.value).to_string();
        replace_row(&f, keys::space_record(&Did::new(WORLD), &space, SCENE, scene), &row).await;
        for input in [&read, &edit] {
            let (code, reply) = f.post(MEMBER_TURN, input.clone(), PLAYER).await;
            assert_eq!(code, StatusCode::CONFLICT);
            assert_no_turn_fields(&reply);
        }
    }
}

/// Spending a turn on the request instead of the verified first admission
/// would advance on an aside, an out-of-turn post or a retry after wraparound.
#[tokio::test]
async fn only_the_first_private_ic_admission_by_the_current_player_advances() {
    let mut f = members_play().await;
    let mut input = ordered_members();
    input["cast"] = json!([PLAYER, OWNER]);
    let opened = succeed(&f, OPEN_MEMBERS, input, OWNER).await;
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space).await;
    let first = succeed(&f, MEMBER_TURN, status(&opened), OWNER).await;
    let aside = succeed(&f, ADMIT, submit(&pds, "aside"), PLAYER).await;
    assert_eq!(aside["published"], true);
    assert_eq!(succeed(&f, MEMBER_TURN, status(&opened), OWNER).await, first);
    *pds.voice.lock().unwrap() = Some(json!({"register":"in-character"}));
    let request = submit(&pds, "speak");
    let post = succeed(&f, ADMIT, request.clone(), PLAYER).await;
    assert_eq!(post["published"], true);
    let next = succeed(&f, MEMBER_TURN, status(&opened), OWNER).await;
    assert_eq!(next["current"], OWNER);
    let extra = succeed(&f, ADMIT, submit(&pds, "extra"), PLAYER).await;
    assert_eq!(extra["published"], true);
    assert_eq!(succeed(&f, MEMBER_TURN, status(&opened), OWNER).await, next);
    let wrapped = succeed(&f, MEMBER_TURN, pass(&next, "back"), OWNER).await;
    assert_eq!(wrapped["current"], PLAYER);
    f.reopen().await;
    assert_eq!(succeed(&f, ADMIT, request, PLAYER).await, post);
    assert_eq!(succeed(&f, MEMBER_TURN, status(&opened), OWNER).await, wrapped);
    task.abort();
}
