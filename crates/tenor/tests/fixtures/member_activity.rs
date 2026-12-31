use std::sync::atomic::Ordering;

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_memberactivity::NSID;
use motet_lexicons::at_motet_pilot_play_membersceneedit::NSID as EDIT;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_lexicons::at_motet_pilot_play_memberturn::NSID as TURN;
use motet_tenor::publication::Publish;
use motet_tenor::spaces::ProfileInput;
use serde_json::{Value, json};

use super::{
    ADMIT, Fixture, MEMBER, OPEN_MEMBERS, OWNER, PLAYER, STRANGER, WORLD, invited, management, memberships,
    private_admission::{QueuePrivate, members_play, personal_pds, submit},
    private_input,
    turns::{self, succeed},
};

fn request() -> Value {
    json!({"world":WORLD})
}

/// Roster access isn't permission to return a title or someone else's turn.
/// A retained queue in an archive must not offer a turn either.
#[tokio::test]
async fn only_the_current_player_sees_the_deadline_and_only_while_playing() {
    let f = members_play().await;
    let mut scene = private_input("open");
    scene["turnDays"] = 3.into();
    scene["cast"] = json!([PLAYER, OWNER]);
    scene["directoryLabel"] = "By the bridge".into();
    let opened = succeed(&f, OPEN_MEMBERS, scene, OWNER).await;
    let turn = succeed(&f, TURN, turns::status(&opened), OWNER).await;
    let other = json!({
        "scene": opened["scene"], "space": opened["space"], "generation": opened["generation"],
        "label": "By the bridge", "yourTurn": false,
    });
    let token = f.token(PLAYER, WORLD, NSID);
    let (code, response) = f.post_token(NSID, request(), &token).await;
    assert_eq!(code, StatusCode::OK, "{response}");
    let mut mine = other.clone();
    mine["yourTurn"] = true.into();
    mine["dueAt"].clone_from(&turn["dueAt"]);
    assert_eq!(response, json!({"world":WORLD,"actor":PLAYER,"entries":[mine]}));
    assert_eq!(f.post_token(NSID, request(), &token).await.0, StatusCode::FORBIDDEN);
    for reader in [MEMBER, OWNER] {
        let response = succeed(&f, NSID, request(), reader).await;
        assert_eq!(response["entries"], json!([other]));
    }
    let archived = management::archive(&f).await;
    assert_eq!(succeed(&f, NSID, request(), PLAYER).await["entries"], json!([other]));
    management::reopen(&f, &archived).await;
    assert_eq!(succeed(&f, NSID, request(), PLAYER).await["entries"], json!([mine]));
    succeed(&f, TURN, turns::pass(&turn, "pass"), PLAYER).await;
    assert_eq!(succeed(&f, NSID, request(), PLAYER).await["entries"], json!([other]));
    let close = json!({"world":WORLD,"scene":opened["scene"],"generation":opened["generation"],
        "action":"close","op":"close","swapRecord":opened["cid"]});
    succeed(&f, EDIT, close, OWNER).await;
    assert_eq!(succeed(&f, NSID, request(), OWNER).await["entries"], json!([other]));
    turns::restrict_clients(&f, opened["space"].as_str().unwrap()).await;
    assert_eq!(succeed(&f, NSID, request(), OWNER).await["entries"], json!([]));
}

/// Neither the decision queue nor publication order says which place has
/// reached readers. Delayed publication of an earlier post cannot move back.
#[tokio::test]
async fn only_published_admissions_advance_the_scene_even_after_restart() {
    let mut f = members_play().await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("one"), OWNER).await;
    let empty = succeed(&f, OPEN_MEMBERS, private_input("two"), OWNER).await;
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space).await;
    let first = succeed(&f, ADMIT, submit(&pds, "first"), PLAYER).await;
    let key = f
        .handle()
        .run(QueuePrivate {
            op: "slow",
            post: submit(&pds, "slow")["post"].take(),
        })
        .await
        .unwrap()
        .unwrap();
    let mut expected = json!({
        "scene": opened["scene"], "space": opened["space"], "generation": opened["generation"],
        "latest":{"epoch":first["epoch"],"seq":first["seq"]}, "yourTurn":false,
    });
    let before = succeed(&f, NSID, request(), MEMBER).await;
    assert_eq!(before["entries"][0], expected);
    assert_eq!(
        before["entries"][1],
        json!({"scene":empty["scene"],"space":empty["space"],
        "generation":empty["generation"],"yourTurn":false})
    );
    let newest = succeed(&f, ADMIT, submit(&pds, "newest"), PLAYER).await;
    assert!(newest["seq"].as_u64().unwrap() > first["seq"].as_u64().unwrap());
    expected["latest"]["seq"].clone_from(&newest["seq"]);
    assert_eq!(succeed(&f, NSID, request(), OWNER).await["entries"][0], expected);
    f.reopen().await;
    assert!(f.handle().run(Publish { key }).await.unwrap().unwrap());
    assert_eq!(succeed(&f, NSID, request(), MEMBER).await["entries"][0], expected);
    task.abort();
}

/// A cursor must not transfer a grant, even to another current member. A
/// stale token from before removal must fail on the very next page.
#[tokio::test]
async fn each_page_belongs_to_one_current_member() {
    let mut f = members_play().await;
    let mut expected = Vec::with_capacity(13);
    for i in 0..13 {
        let scene = succeed(&f, OPEN_MEMBERS, private_input(&format!("open-{i}")), OWNER).await;
        expected.push(scene["generation"].as_str().unwrap().to_owned());
    }
    expected.sort_unstable();
    let active = invited::invited(&mut f).await;
    let offer = succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    let joined = succeed(&f, MEMBERSHIP, accept, STRANGER).await;
    let first = succeed(&f, NSID, request(), STRANGER).await;
    let next = json!({"world":WORLD,"cursor":first["cursor"]});
    assert_eq!(f.post(NSID, next.clone(), OWNER).await.0, StatusCode::BAD_REQUEST);
    let second = succeed(&f, NSID, next.clone(), STRANGER).await;
    let actual: Vec<_> = [&first, &second]
        .into_iter()
        .flat_map(|page| page["entries"].as_array().unwrap())
        .map(|entry| entry["generation"].as_str().unwrap())
        .collect();
    assert_eq!(actual, expected);
    active.store(false, Ordering::SeqCst);
    assert_eq!(f.post(NSID, next.clone(), STRANGER).await.0, StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    let stale = f.token(STRANGER, WORLD, NSID);
    let leave = memberships::respond(&joined["revision"], "leave");
    succeed(&f, MEMBERSHIP, leave, STRANGER).await;
    let (status, reply) = f.post_token(NSID, next, &stale).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(reply.get("entries").is_none());
}

/// A private profile alone isn't an opted-in scene policy. Conversely a
/// public profile must not make its private scene directory discoverable.
#[tokio::test]
async fn no_activity_for_legacy_or_mixed_worlds() {
    let mut legacy = Fixture::new().await;
    legacy.members_play = true;
    assert_eq!(legacy.post(NSID, request(), OWNER).await.0, StatusCode::FORBIDDEN);
    let mut mixed = Fixture::with_hosting(
        true,
        ProfileInput {
            public: true,
            ..ProfileInput::default()
        },
        true,
    )
    .await;
    mixed.members_play = true;
    let mut scene = private_input("mixed");
    scene["directoryLabel"] = "Never public".into();
    succeed(&mixed, OPEN_MEMBERS, scene, OWNER).await;
    for (actor, status) in [(OWNER, StatusCode::NOT_IMPLEMENTED), (STRANGER, StatusCode::FORBIDDEN)] {
        let (code, reply) = mixed.post(NSID, request(), actor).await;
        assert_eq!(code, status, "{reply}");
        assert!(reply.get("entries").is_none());
        assert!(!reply.to_string().contains("Never public"));
    }
}
