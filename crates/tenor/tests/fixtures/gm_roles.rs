use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_applications::NSID as APPLICATIONS;
use motet_lexicons::at_motet_pilot_play_editlore::NSID as LORE;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID;
use motet_lexicons::at_motet_pilot_play_memberlore::NSID as MEMBER_LORE;
use motet_lexicons::at_motet_pilot_play_memberoverview::NSID as OVERVIEW;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_lexicons::at_motet_pilot_play_memberturn::NSID as MEMBER_TURN;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use motet_rules::Did;
use motet_tenor::spaces::{self, WORLD_MEMBER_ROLE};
use serde_json::{Value, json};

use super::{
    CLOSE, CONTROLS, Fixture, GM, OPEN, OPEN_MEMBERS, OWNER, PLAYER, STRANGER, WORLD, WRITE_MEMBERSHIP, management,
    membership, memberships,
    private_admission::members_play,
    private_input,
    turns::{self, succeed},
    write,
};

fn status(private: bool) -> Value {
    json!({"world":WORLD,"membersOnly":private,"action":"status"})
}

pub(super) fn set(snapshot: &Value, op: &str, duties: &[&str]) -> Value {
    let target = snapshot.pointer("/members/0").expect("roster includes the new member");
    json!({"world":WORLD, "membersOnly":snapshot["membersOnly"], "action":"set", "op":op,
        "member":target["member"], "revision":target["revision"], "duties":duties})
}

pub(super) async fn join(f: &Fixture) -> Value {
    let offer = succeed(f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let revision = offer
        .pointer("/invitations/0/revision")
        .expect("invitation has a revision");
    let joined = succeed(f, MEMBERSHIP, memberships::respond(revision, "accept"), STRANGER).await;
    let private = joined
        .get("membersOnly")
        .and_then(Value::as_bool)
        .expect("members can see World visibility");
    succeed(f, NSID, status(private), OWNER).await
}

fn lore() -> Value {
    json!({"world":WORLD,"action":"create","op":"page",
        "content":{"title":"Staircase","body":"Clock tower.","links":[],"info":[]}})
}

/// A generic GM role would leak the audit or confer unrelated powers.
/// Replacing one duty with another must also close the old retry path.
#[tokio::test]
async fn only_the_owner_can_replace_duties_and_only_selected_actions_are_delegated() {
    let mut f = Fixture::public().await;
    let initial = join(&f).await;
    let scenes = set(&initial, "appoint", &["scenes"]);
    for invalid in [
        set(&initial, "appoint", &["scenes", "scenes"]),
        set(&initial, "appoint", &["lore", "scenes"]),
        set(&initial, "appoint", &["applications"]),
    ] {
        assert_eq!(f.post(NSID, invalid, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    for actor in [GM, STRANGER] {
        assert_eq!(f.post(NSID, scenes.clone(), actor).await.0, StatusCode::FORBIDDEN);
    }
    let token = f.token(OWNER, WORLD, NSID);
    assert_eq!(f.post_token(NSID, status(false), &token).await.0, StatusCode::OK);
    assert_eq!(
        f.post_token(NSID, scenes.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    let appointed = succeed(&f, NSID, scenes.clone(), OWNER).await;
    let own = succeed(&f, NSID, status(false), STRANGER).await;
    assert_eq!(own["duties"], json!(["scenes"]));
    assert!(own.get("members").is_none());
    let controls = f.token(STRANGER, WORLD, CONTROLS);
    assert_eq!(f.controls(WORLD, &controls).await.1["close"], true);
    let scene = json!({"world":WORLD,"op":"open","title":"Morning","turnDays":7,"cast":[PLAYER]});
    let opened = succeed(&f, OPEN, scene.clone(), STRANGER).await;
    let turn = succeed(&f, TURN, turns::status(&opened), STRANGER).await;
    let assign = turns::assign(&turn, "assign", PLAYER);
    assert_eq!(succeed(&f, TURN, assign.clone(), STRANGER).await["current"], PLAYER);
    assert_eq!(f.post(LORE, lore(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let close_token = f.token(STRANGER, WORLD, CLOSE);
    let next = set(&appointed, "replace", &["characters", "lore", "moderation"]);
    let replaced = succeed(&f, NSID, next, OWNER).await;
    f.reopen().await;
    assert_eq!(succeed(&f, NSID, scenes, OWNER).await, replaced);
    assert_eq!(f.controls(WORLD, &controls).await.1["close"], false);
    let close = json!({"world":WORLD,"scene":opened["scene"],"swapRecord":opened["cid"],"op":"close"});
    assert_eq!(f.post_token(CLOSE, close, &close_token).await.0, StatusCode::FORBIDDEN);
    for (method, body) in [
        (OPEN, scene),
        (TURN, assign),
        (APPLICATIONS, json!({"world":WORLD,"action":"list"})),
        (
            MEMBERSHIP,
            json!({"world":WORLD,"action":"invite","member":"did:plc:other","op":"invite"}),
        ),
    ] {
        assert_eq!(f.post(method, body, STRANGER).await.0, StatusCode::FORBIDDEN);
    }
    succeed(&f, LORE, lore(), STRANGER).await;
    let gms = spaces::world_space(&Did::new(WORLD), spaces::GMS).unwrap();
    assert!(
        !spaces::access(f.handle().reader(), &gms, Some(STRANGER))
            .await
            .unwrap()
            .read
    );
    let audit = f.audit().await;
    let action = format!("{NSID}.set");
    let changes = audit.iter().filter(|row| row["action"] == action);
    assert_eq!(changes.count(), 2);
    assert!(
        audit
            .iter()
            .any(|row| row["action"] == LORE && row["actor"] == STRANGER)
    );
}

/// A CID alone cannot distinguish a byte-for-byte rejoin. A stale form or
/// receipt must not appoint the new member or resurrect the former duties.
#[tokio::test]
async fn identical_membership_and_role_replacement_cancel_open_forms_and_duties() {
    let f = Fixture::public().await;
    join(&f).await;
    let mut member = write(WRITE_MEMBERSHIP, STRANGER, &membership(STRANGER, &[WORLD_MEMBER_ROLE]));
    member.action = OpAction::Update;
    f.admin(vec![member.clone()]).await;
    let first = succeed(&f, NSID, status(false), OWNER).await;
    let grant = set(&first, "first", &["lore"]);
    let appointed = succeed(&f, NSID, grant.clone(), OWNER).await;
    let mut remove = member.clone();
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    member.action = OpAction::Create;
    f.admin(vec![member]).await;
    for stale in [set(&first, "delayed", &["lore"]), set(&appointed, "late", &["scenes"])] {
        assert_eq!(f.post(NSID, stale, OWNER).await.0, StatusCode::CONFLICT);
    }
    let current = succeed(&f, NSID, grant, OWNER).await;
    assert_eq!(current["members"][0]["duties"], json!([]));
    assert_eq!(f.post(LORE, lore(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let again = set(&current, "again", &["lore"]);
    let second = succeed(&f, NSID, again, OWNER).await;
    let mut role = write(
        "group.opensocial.role",
        WORLD_MEMBER_ROLE,
        &json!({"displayName":"Players"}),
    );
    role.action = OpAction::Update;
    f.admin(vec![role]).await;
    assert_eq!(
        f.post(NSID, set(&second, "stale", &["scenes"]), OWNER).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(f.post(LORE, lore(), STRANGER).await.0, StatusCode::FORBIDDEN);
}

/// A stale appointment must not survive the owner's loss of authority or
/// substitute a receipt for live permission to manage the roster.
#[tokio::test]
async fn owner_grants_are_checked_again_even_for_completed_operations() {
    let f = Fixture::public().await;
    let roster = join(&f).await;
    let grant = set(&roster, "first", &["lore"]);
    let current = succeed(&f, NSID, grant.clone(), OWNER).await;
    succeed(&f, LORE, lore(), STRANGER).await;
    for changed in [set(&roster, "first", &["scenes"]), set(&current, "first", &["lore"])] {
        assert_eq!(f.post(NSID, changed, OWNER).await.0, StatusCode::CONFLICT);
    }
    // Keep the owner's RPC and appointment grants but withdraw repo writes.
    let grants = json!({"grants":[{"role":"owner","assignable":["gm"],"scopes":[
        "space:*?authority=*&collection=*", "rpc:*"
    ]}]});
    let mut permissions = write("group.opensocial.permissions", "self", &grants);
    permissions.action = OpAction::Update;
    f.admin(vec![permissions]).await;
    assert_eq!(
        succeed(&f, NSID, status(false), STRANGER).await["duties"],
        json!(["lore"])
    );
    assert_eq!(f.post(LORE, lore(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let mut owner = write(WRITE_MEMBERSHIP, OWNER, &membership(OWNER, &["gm"]));
    owner.action = OpAction::Update;
    f.admin(vec![owner]).await;
    for (method, body, actor) in [
        (LORE, lore(), STRANGER),
        (NSID, status(false), STRANGER),
        (NSID, grant, OWNER),
    ] {
        assert_eq!(f.post(method, body, actor).await.0, StatusCode::FORBIDDEN);
    }
}

/// A mismatched audience must never return the private roster. An archive
/// may narrow access, but must not accept a replacement that adds duties.
#[tokio::test]
async fn private_roles_require_the_right_audience_and_archives_allow_revocation() {
    let f = members_play().await;
    let initial = join(&f).await;
    assert_eq!(f.post(NSID, status(false), OWNER).await.0, StatusCode::FORBIDDEN);
    let grant = set(&initial, "grant", &["scenes", "lore"]);
    let appointed = succeed(&f, NSID, grant, OWNER).await;
    let summary = json!({"world":WORLD});
    let assigned = succeed(&f, OVERVIEW, summary.clone(), STRANGER).await;
    assert_eq!(assigned["duties"], json!(["scenes", "lore"]));
    assert!(
        succeed(&f, OVERVIEW, summary.clone(), PLAYER)
            .await
            .get("duties")
            .is_none()
    );
    let page = succeed(&f, MEMBER_LORE, lore(), STRANGER).await;
    assert_eq!(page["canEdit"], true);
    let mut open = private_input("start");
    open["turnDays"] = 7.into();
    let opened = succeed(&f, OPEN_MEMBERS, open, STRANGER).await;
    let turn = succeed(&f, MEMBER_TURN, turns::status(&opened), STRANGER).await;
    let assign = turns::assign(&turn, "next", PLAYER);
    assert_eq!(succeed(&f, MEMBER_TURN, assign, STRANGER).await["current"], PLAYER);
    let archived = management::archive(&f).await;
    let add = set(&appointed, "add", &["characters"]);
    assert_eq!(f.post(NSID, add, OWNER).await.0, StatusCode::CONFLICT);
    let revoked = succeed(&f, NSID, set(&appointed, "revoke", &[]), OWNER).await;
    assert_eq!(revoked["archived"], true);
    management::reopen(&f, &archived).await;
    assert!(succeed(&f, OVERVIEW, summary, STRANGER).await.get("duties").is_none());
    assert_eq!(f.post(MEMBER_LORE, lore(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let read = succeed(&f, MEMBER_LORE, json!({"world":WORLD,"action":"list"}), STRANGER).await;
    assert_eq!(read["canEdit"], false);
    assert_eq!(read["pages"], page["pages"]);
}
