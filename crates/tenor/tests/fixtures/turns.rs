use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use chrono::{DateTime, TimeDelta, Utc};
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use motet_rules::Did;
use motet_rules::world::Command;
use motet_tenor::shard::{Entry, Mutation, Write};
use motet_tenor::spaces::SpaceWrite;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    CLOSE, Fixture, GM, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SET_CAST, STRANGER, WORLD, WRITE_MEMBERSHIP, away,
    cutoff, invited, membership, private_input, write,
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
    f.admin(vec![SpaceWrite {
        action: OpAction::Delete,
        collection: WRITE_MEMBERSHIP.into(),
        rkey: PLAYER.into(),
        value: None,
        swap: None,
    }])
    .await;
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
async fn private_and_closing_worlds_refuse_even_owner_turn_reads_and_retries() {
    let mut private = Fixture::with_scene_policy(true).await;
    invited::invited(&mut private).await;
    let mut ordered = private_input("private");
    ordered["turnDays"] = 14.into();
    assert_eq!(
        private.post(OPEN_MEMBERS, ordered, OWNER).await.0,
        StatusCode::BAD_REQUEST
    );
    let opened = succeed(&private, OPEN_MEMBERS, private_input("private"), OWNER).await;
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
