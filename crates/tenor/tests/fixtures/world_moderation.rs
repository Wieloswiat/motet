use std::sync::atomic::Ordering;
use std::time::Duration;

use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as ROLES;
use motet_lexicons::at_motet_pilot_play_memberturn::NSID as MEMBER_TURN;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use motet_lexicons::at_motet_pilot_play_worldmoderation::NSID;
use motet_tenor::spaces::WORLD_MEMBER_ROLE;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    ADMIT, Fixture, GM, OPEN_MEMBERS, OWNER, PLAYER, STRANGER, WORLD, WRITE_MEMBERSHIP, away, gm_roles, management,
    membership,
    private_admission::{members_play, personal_pds, submit},
    private_input,
    turns::{self, succeed},
    write,
};

fn status(private: bool) -> Value {
    json!({"world":WORLD,"membersOnly":private,"action":"status"})
}

fn change(snapshot: &Value, member: &str, action: &str, op: &str) -> Value {
    let target = snapshot
        .get("members")
        .and_then(Value::as_array)
        .expect("roster contains a member list")
        .iter()
        .find(|row| row.get("member").and_then(Value::as_str) == Some(member))
        .expect("target member is on the roster");
    json!({"world":WORLD,"membersOnly":snapshot["membersOnly"],"action":action,
        "member":member,"revision":target["revision"],"op":op})
}

async fn ordinary_player(f: &Fixture) {
    let mut row = write(WRITE_MEMBERSHIP, PLAYER, &membership(PLAYER, &[WORLD_MEMBER_ROLE]));
    row.action = OpAction::Update;
    f.admin(vec![row]).await;
}

/// Re-deciding an old admission, refusal or moderation request would undo a
/// later decision. An unchanged membership alone cannot detect a full cycle.
#[tokio::test]
async fn suspension_limits_new_play_and_replays_never_change_a_later_decision() {
    let mut f = Fixture::public().await;
    gm_roles::join(&f).await;
    let opened = turns::open(&f, &[STRANGER]).await;
    let scene = opened["scene"].as_str().unwrap();
    let before = f.admit(scene, STRANGER, "before").await;
    assert_eq!(before["status"], "admitted");
    let token = f.token(OWNER, WORLD, NSID);
    let (code, live) = f.post_token(NSID, status(false), &token).await;
    assert_eq!(code, StatusCode::OK);
    let suspend = change(&live, STRANGER, "suspend", "stop");
    assert_eq!(
        f.post_token(NSID, suspend.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    let mut extra = suspend.clone();
    extra["report"] = "private note".into();
    assert_eq!(f.post(NSID, extra, OWNER).await.0, StatusCode::BAD_REQUEST);
    let stopped = succeed(&f, NSID, suspend.clone(), OWNER).await;
    assert_eq!(stopped["members"][0]["suspended"], true);
    f.reopen().await;
    assert_eq!(succeed(&f, NSID, suspend.clone(), OWNER).await, stopped);
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    assert_eq!(turn["eligible"], json!([OWNER]));
    assert_eq!(f.admit(scene, STRANGER, "before").await, before);
    let refusal = f.admit(scene, STRANGER, "during").await;
    assert_eq!(refusal["reason"], "Suspended");
    let reused = change(&stopped, STRANGER, "reinstate", "stop");
    assert_eq!(f.post(NSID, reused, OWNER).await.0, StatusCode::CONFLICT);
    let resume = change(&stopped, STRANGER, "reinstate", "resume");
    let resumed = succeed(&f, NSID, resume, OWNER).await;
    assert_eq!(resumed["members"][0]["suspended"], false);
    for conflict in [
        change(&live, STRANGER, "suspend", "stale"),
        change(&resumed, STRANGER, "suspend", "stop"),
    ] {
        assert_eq!(f.post(NSID, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(succeed(&f, NSID, suspend, OWNER).await, resumed);
    assert_eq!(f.admit(scene, STRANGER, "during").await, refusal);
    assert_eq!(f.admit(scene, STRANGER, "after").await["status"], "admitted");
    let audit = f.audit().await;
    let action = format!("{NSID}.suspend");
    let mut changes = audit.iter().filter(|row| row["action"] == action);
    let row = changes.next().unwrap();
    assert_eq!(row["actor"], OWNER);
    assert_eq!(row["subject"], format!("at://{STRANGER}"));
    assert!(changes.next().is_none());
}

/// Appointments must be current on both sides. A cached roster would let a
/// former moderator act, or let a moderator override a newly appointed GM.
#[tokio::test]
async fn moderators_cannot_target_peers_or_reuse_an_old_appointment() {
    let f = Fixture::public().await;
    let initial = gm_roles::join(&f).await;
    let grant = gm_roles::set(&initial, "grant", &["moderation"]);
    let appointed = succeed(&f, ROLES, grant, OWNER).await;
    ordinary_player(&f).await;
    for actor in [GM, PLAYER] {
        assert_eq!(f.post(NSID, status(false), actor).await.0, StatusCode::FORBIDDEN);
    }
    let list = succeed(&f, NSID, status(false), STRANGER).await;
    assert_eq!(list["members"].as_array().unwrap().len(), 1);
    let mut edit = change(&list, PLAYER, "suspend", "first");
    for target in [STRANGER, OWNER, "did:plc:outside"] {
        edit["member"] = target.into();
        assert_eq!(f.post(NSID, edit.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    }
    edit["member"] = PLAYER.into();
    let stopped = succeed(&f, NSID, edit.clone(), STRANGER).await;
    let resume = change(&stopped, PLAYER, "reinstate", "late");
    let revoke = gm_roles::set(&appointed, "revoke", &[]);
    succeed(&f, ROLES, revoke, OWNER).await;
    for request in [edit, status(false), resume.clone()] {
        assert_eq!(f.post(NSID, request, STRANGER).await.0, StatusCode::FORBIDDEN);
    }
    let roles = succeed(&f, ROLES, status(false), OWNER).await;
    let appoint = |member, duty, op| {
        let mut grant = change(&roles, member, "set", op);
        grant["duties"] = json!([duty]);
        grant
    };
    succeed(&f, ROLES, appoint(STRANGER, "moderation", "again"), OWNER).await;
    assert_eq!(f.post(NSID, resume, STRANGER).await.0, StatusCode::CONFLICT);
    let fresh = succeed(&f, NSID, status(false), STRANGER).await;
    succeed(&f, ROLES, appoint(PLAYER, "lore", "peer"), OWNER).await;
    assert_eq!(succeed(&f, NSID, status(false), STRANGER).await["members"], json!([]));
    let peer = change(&fresh, PLAYER, "reinstate", "peer");
    assert_eq!(f.post(NSID, peer, STRANGER).await.0, StatusCode::CONFLICT);
    let owner = succeed(&f, NSID, status(false), OWNER).await;
    let reinstate = change(&owner, PLAYER, "reinstate", "owner");
    succeed(&f, NSID, reinstate.clone(), OWNER).await;
    // Leave delegation and roster grants intact, remove only worldModeration.
    let grants = json!({"grants":[{"role":"owner","assignable":["gm"],"scopes":[
        "space:*?authority=*&collection=*", "rpc:at.motet.pilot.play.membership", "rpc:at.motet.pilot.play.gmRoles"
    ]}]});
    let mut permissions = write("group.opensocial.permissions", "self", &grants);
    permissions.action = OpAction::Update;
    f.admin(vec![permissions]).await;
    assert_eq!(f.post(NSID, reinstate, OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, status(false), STRANGER).await.0, StatusCode::FORBIDDEN);
}

/// Tying suspension to a membership CID would clear it on departure or
/// revive an old reinstatement form after an identical rejoin.
#[tokio::test]
async fn identical_rejoin_keeps_suspension_but_invalidates_pending_changes() {
    let f = Fixture::public().await;
    gm_roles::join(&f).await;
    ordinary_player(&f).await;
    let initial = succeed(&f, NSID, status(false), OWNER).await;
    let stop = change(&initial, PLAYER, "suspend", "stop");
    let stopped = succeed(&f, NSID, stop, OWNER).await;
    let stale = change(&stopped, PLAYER, "reinstate", "stale");
    let member = write(WRITE_MEMBERSHIP, PLAYER, &membership(PLAYER, &[WORLD_MEMBER_ROLE]));
    let mut remove = member.clone();
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    assert_eq!(f.post(NSID, stale.clone(), OWNER).await.0, StatusCode::CONFLICT);
    f.admin(vec![member]).await;
    assert_eq!(f.post(NSID, stale, OWNER).await.0, StatusCode::CONFLICT);
    let opened = turns::open(&f, &[PLAYER]).await;
    assert_eq!(
        f.admit(opened["scene"].as_str().unwrap(), PLAYER, "new").await["reason"],
        "Suspended"
    );
    let live = succeed(&f, NSID, status(false), OWNER).await;
    succeed(&f, NSID, change(&live, PLAYER, "reinstate", "allow"), OWNER).await;
}

/// Suspension during a verified read must still win at admission. Reading
/// only the credential or a stale receipt would bypass it or leak the roster.
#[tokio::test]
async fn private_play_rechecks_suspension_and_archives_freeze_moderation() {
    let f = members_play().await;
    let roster = gm_roles::join(&f).await;
    let grant = gm_roles::set(&roster, "grant", &["moderation"]);
    succeed(&f, ROLES, grant, OWNER).await;
    ordinary_player(&f).await;
    let mut input = private_input("start");
    input["turnDays"] = 3.into();
    input["cast"] = json!([PLAYER, OWNER]);
    let initial = succeed(&f, NSID, status(true), STRANGER).await;
    let opened = succeed(&f, OPEN_MEMBERS, input, OWNER).await;
    assert_eq!(succeed(&f, NSID, status(true), STRANGER).await, initial);
    let turn = turns::status(&opened);
    let reader = succeed(&f, MEMBER_TURN, turn.clone(), STRANGER).await;
    assert_eq!(reader["canAssign"], false);
    let assign = turns::assign(&reader, "assign", OWNER);
    assert_eq!(f.post(MEMBER_TURN, assign, STRANGER).await.0, StatusCode::FORBIDDEN);
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space).await;
    let aside = submit(&pds, "before");
    let admitted = succeed(&f, ADMIT, aside.clone(), PLAYER).await;
    assert_eq!(admitted["published"], true);
    let stop = change(&initial, PLAYER, "suspend", "confidential-stop");
    let racing = submit(&pds, "racing");
    pds.block.store(true, Ordering::SeqCst);
    let suspend = async {
        tokio::time::timeout(Duration::from_secs(3), pds.started.notified())
            .await
            .unwrap();
        let stopped = succeed(&f, NSID, stop.clone(), STRANGER).await;
        pds.proceed.notify_one();
        stopped
    };
    let (refusal, stopped) = tokio::join!(succeed(&f, ADMIT, racing.clone(), PLAYER), suspend);
    assert_eq!(refusal["reason"], "Suspended");
    assert_eq!(succeed(&f, ADMIT, aside, PLAYER).await, admitted);
    assert_eq!(
        f.post(ADMIT, submit(&pds, "during"), PLAYER).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        succeed(&f, MEMBER_TURN, turn.clone(), OWNER).await["eligible"],
        json!([OWNER])
    );
    assert_eq!(succeed(&f, MEMBER_TURN, turn, PLAYER).await["canPass"], false);
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
    away::assert_sealed(&f, &["confidential-stop"]).await;
    let mut wrong = stop.clone();
    wrong["membersOnly"] = false.into();
    for request in [status(false), wrong] {
        let (code, body) = f.post(NSID, request, STRANGER).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert!(body.get("members").is_none());
    }
    let archived = management::archive(&f).await;
    let resume = change(&stopped, PLAYER, "reinstate", "resume");
    assert_eq!(f.post(NSID, resume.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    assert_eq!(succeed(&f, NSID, stop, STRANGER).await["archived"], true);
    management::reopen(&f, &archived).await;
    succeed(&f, NSID, resume, STRANGER).await;
    assert_eq!(succeed(&f, ADMIT, racing, PLAYER).await, refusal);
    assert_eq!(
        succeed(&f, ADMIT, submit(&pds, "after"), PLAYER).await["published"],
        true
    );
    task.abort();
}
