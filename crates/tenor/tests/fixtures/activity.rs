use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_applications::NSID as APPLICATIONS;
use motet_lexicons::at_motet_pilot_play_listactivity::NSID;
use motet_lexicons::at_motet_pilot_play_listmemberworlds::NSID as DIRECTORY;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use serde_json::{Value, json};

use super::turns::succeed;
use super::{
    CLOSE, Fixture, LATE_APPLICANT, OPEN, OWNER, PLAYER, ProfileInput, STRANGER, WORLD, applications, away, cutoff,
    invited, management, member_worlds, memberships, turns,
};

async fn request(f: &Fixture, actor: &str, input: Value) -> (StatusCode, Value) {
    f.post_token(NSID, input, &f.token(actor, f.hosting.service_did(), NSID))
        .await
}

async fn page(f: &Fixture, actor: &str, input: Value) -> Value {
    let (status, reply) = request(f, actor, input).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply.get("actor").and_then(Value::as_str), Some(actor));
    reply
}

async fn assert_activity(f: &Fixture, actor: &str, items: &[Value]) {
    assert_eq!(page(f, actor, json!({})).await, json!({"actor":actor,"items":items}));
}

async fn accept_invitation(f: &Fixture, offer: &Value) -> Value {
    let revision = offer
        .pointer("/invitations/0/revision")
        .expect("outstanding invitation");
    succeed(f, MEMBERSHIP, memberships::respond(revision, "accept"), STRANGER).await
}

fn public_profile() -> ProfileInput {
    ProfileInput {
        public: true,
        display_name: Some("The Reach".into()),
        ..ProfileInput::default()
    }
}

/// A directory token or a World-scoped token must not unlock account-wide
/// activity. Reading an invitation must neither accept it nor reveal a private profile.
#[tokio::test]
async fn only_a_fresh_tenor_token_shows_the_recipients_outstanding_invitation() {
    let mut f = Fixture::new().await;
    let offer = succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let tenor = f.hosting.service_did();
    for token in [
        f.token(STRANGER, WORLD, NSID),
        f.token(STRANGER, tenor, DIRECTORY),
        f.token_at(STRANGER, tenor, NSID, 0),
    ] {
        assert_eq!(f.post_token(NSID, json!({}), &token).await.0, StatusCode::UNAUTHORIZED);
    }
    for body in [json!({"actor":STRANGER}), json!({"cursor":null}), json!({"cursor":""})] {
        assert_eq!(request(&f, OWNER, body).await.0, StatusCode::BAD_REQUEST);
    }
    assert_activity(&f, OWNER, &[]).await;
    let token = f.token(STRANGER, tenor, NSID);
    let (status, reply) = f.post_token(NSID, json!({}), &token).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(
        reply,
        json!({"actor":STRANGER,"items":[{"kind":"invited","world":WORLD}]})
    );
    f.reopen().await;
    assert_eq!(f.post_token(NSID, json!({}), &token).await.0, StatusCode::UNAUTHORIZED);
    accept_invitation(&f, &offer).await;
    assert_activity(&f, STRANGER, &[]).await;
}

/// Filtering on the profile alone could disclose a members-only invitation
/// in public activity even when the recipient can use the private directory.
#[tokio::test]
async fn a_public_profile_does_not_make_members_only_activity_public() {
    let mut f = Fixture::with_profile(true, public_profile()).await;
    f.members_play = true;
    succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let token = f.token(STRANGER, f.hosting.service_did(), DIRECTORY);
    let (status, directory) = f.post_token(DIRECTORY, json!({}), &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(directory["worlds"][0]["status"], "invited");
    assert_activity(&f, STRANGER, &[]).await;
}

/// Limiting private play to invited accounts must not refuse everyone's
/// activity, or hide public Worlds from players on another host.
#[tokio::test]
async fn an_invited_tenor_shows_public_activity_to_hosted_and_foreign_players() {
    let mut f = Fixture::with_profile(false, public_profile()).await;
    let _active = invited::invited(&mut f).await;
    succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let invitation = json!({"kind":"invited","world":WORLD,"worldName":"The Reach"});
    assert_activity(&f, OWNER, &[]).await;
    assert_activity(&f, STRANGER, std::slice::from_ref(&invitation)).await;
    invited::document(&f, STRANGER, "https://elsewhere.test");
    assert_activity(&f, STRANGER, &[invitation]).await;

    let mut private = Fixture::with_profile(true, public_profile()).await;
    let _active = invited::invited(&mut private).await;
    succeed(&private, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    assert_activity(&private, STRANGER, &[]).await;
}

fn application(kind: &str, result: &Value) -> Value {
    let updated = result
        .pointer("/applications/0/updatedAt")
        .and_then(Value::as_str)
        .expect("application update time");
    json!({"kind":kind,"world":WORLD,"worldName":"The Reach","updatedAt":updated})
}

/// Reusing a review queue would show the owner other players' decisions,
/// copy answers and notes, or lose a final decision once review ends.
#[tokio::test]
async fn each_applicant_sees_only_their_current_status_without_private_text() {
    let f = Fixture::public().await;
    let terms = applications::recruit(&f, "approval", "Your character", None).await;
    let first = succeed(&f, APPLICATIONS, applications::submit(&terms), STRANGER).await;
    assert_activity(&f, STRANGER, &[application("pending", &first)]).await;
    assert_activity(&f, OWNER, &[]).await;
    assert_activity(&f, LATE_APPLICANT, &[]).await;

    let second = succeed(&f, APPLICATIONS, applications::submit(&terms), LATE_APPLICANT).await;
    let ask = json!({"world":WORLD,"action":"revise","op":"ask","member":STRANGER,
        "version":first["applications"][0]["version"],"note":"Can you add a surname?"});
    let revised = succeed(&f, APPLICATIONS, ask, OWNER).await;
    assert_activity(&f, STRANGER, &[application("revise", &revised)]).await;
    assert_activity(&f, LATE_APPLICANT, &[application("pending", &second)]).await;

    let decline = json!({"world":WORLD,"action":"decline","op":"decline","member":STRANGER,
        "version":revised["applications"][0]["version"],"note":"We already have a ranger."});
    let refused = succeed(&f, APPLICATIONS, decline, OWNER).await;
    let withdraw =
        json!({"world":WORLD,"action":"withdraw","op":"withdraw","version":second["applications"][0]["version"]});
    succeed(&f, APPLICATIONS, withdraw, LATE_APPLICANT).await;
    assert_activity(&f, STRANGER, &[application("declined", &refused)]).await;
    assert_activity(&f, LATE_APPLICANT, &[]).await;
}

fn turn(scene: &Value, status: &Value, title: &str) -> Value {
    let due = status
        .get("dueAt")
        .and_then(Value::as_str)
        .expect("current turn deadline");
    json!({"kind":"turn","world":WORLD,"worldName":"The Reach","scene":scene["scene"],
        "sceneCid":scene["cid"],"title":title,"dueAt":due})
}

/// A signed cast alone could suggest a passed, absent or revoked player.
/// Skipping an Away player only in the response would let them reclaim the
/// turn when they return, contradicting the live scene.
#[tokio::test]
async fn turns_follow_live_eligibility_and_disappear_on_closure_or_archive() {
    let f = Fixture::with_profile(false, public_profile()).await;
    let offer = succeed(&f, MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    assert_activity(
        &f,
        STRANGER,
        &[json!({"kind":"invited","world":WORLD,"worldName":"The Reach"})],
    )
    .await;
    let joined = accept_invitation(&f, &offer).await;

    let scene = turns::open(&f, &[OWNER, PLAYER, STRANGER]).await;
    let first = succeed(&f, TURN, turns::status(&scene), OWNER).await;
    let assigned = succeed(&f, TURN, turns::assign(&first, "assign", PLAYER), OWNER).await;
    assert_activity(&f, PLAYER, &[turn(&scene, &assigned, "Crossing")]).await;
    assert_activity(&f, OWNER, &[]).await;
    let next = succeed(&f, TURN, turns::pass(&assigned, "pass"), PLAYER).await;
    assert_activity(&f, PLAYER, &[]).await;
    assert_activity(&f, STRANGER, &[turn(&scene, &next, "Crossing")]).await;

    away::change(&f, STRANGER, "set", "leave").await;
    assert_activity(&f, STRANGER, &[]).await;
    away::change(&f, STRANGER, "clear", "return").await;
    let skipped = succeed(&f, TURN, turns::status(&scene), OWNER).await;
    assert_eq!(skipped["current"], OWNER);

    let restored = succeed(&f, TURN, turns::assign(&skipped, "restore", STRANGER), OWNER).await;
    assert_activity(&f, STRANGER, &[turn(&scene, &restored, "Crossing")]).await;
    let remove = json!({"world":WORLD,"action":"remove","op":"remove","member":STRANGER,"revision":joined["revision"]});
    succeed(&f, MEMBERSHIP, remove, OWNER).await;
    assert_activity(&f, STRANGER, &[]).await;
    let live = succeed(&f, TURN, turns::status(&scene), OWNER).await;
    let expected = [turn(&scene, &live, "Crossing")];
    assert_activity(&f, OWNER, &expected).await;

    let archived = management::archive(&f).await;
    assert_activity(&f, OWNER, &[]).await;
    management::reopen(&f, &archived).await;
    assert_activity(&f, OWNER, &expected).await;
    let close = json!({"world":WORLD,"scene":scene["scene"],"op":"close","swapRecord":scene["cid"]});
    succeed(&f, CLOSE, close, OWNER).await;
    assert_activity(&f, OWNER, &[]).await;
}

/// Looking only at the caller could hide a turn until the Away player returns.
/// The skip must survive restart, and a second read must not invalidate a pass.
#[tokio::test]
async fn the_next_player_can_discover_a_skipped_turn_without_passing_it() {
    let mut f = Fixture::with_profile(false, public_profile()).await;
    let scene = turns::open(&f, &[OWNER, PLAYER]).await;
    away::change(&f, OWNER, "set", "leave").await;
    let discovered = page(&f, PLAYER, json!({})).await;
    f.reopen().await;
    away::change(&f, OWNER, "clear", "return").await;
    let live = succeed(&f, TURN, turns::status(&scene), PLAYER).await;
    assert_eq!(live["current"], PLAYER);
    assert_eq!(
        discovered,
        json!({"actor":PLAYER,"items":[turn(&scene, &live, "Crossing")]})
    );
    assert_activity(&f, OWNER, &[]).await;
    assert_eq!(page(&f, PLAYER, json!({})).await, discovered);
    let passed = succeed(&f, TURN, turns::pass(&live, "pass"), PLAYER).await;
    assert_eq!(passed["current"], OWNER);
}

/// Counting matches instead of candidates could scan a shard. Resuming at
/// the wrong World or scene could repeat the decision or skip a turn.
#[tokio::test]
async fn empty_and_partial_pages_resume_only_for_the_same_player_and_recheck_visibility() {
    let f = Fixture::public().await;
    let terms = applications::recruit(&f, "approval", "Your character", None).await;
    let sent = succeed(&f, APPLICATIONS, applications::submit(&terms), STRANGER).await;
    let accept = applications::accept(&terms, &sent["applications"][0]["version"]);
    let approved = succeed(&f, APPLICATIONS, accept, OWNER).await;

    let mut expected = Vec::with_capacity(6);
    expected.push(application("accepted", &approved));
    for (opened, title) in ["Watch", "Gate", "Road", "Hill", "Camp"].into_iter().enumerate() {
        if opened == 4 {
            // Four queues exactly fill the page, but there is nothing left to check.
            assert_activity(&f, OWNER, &[]).await;
        }
        let input = json!({"world":WORLD,"op":title,"title":title,"cast":[STRANGER,OWNER],"turnDays":3});
        let scene = succeed(&f, OPEN, input, OWNER).await;
        let status = succeed(&f, TURN, turns::status(&scene), STRANGER).await;
        expected.push(turn(&scene, &status, title));
    }
    expected[1..].sort_unstable_by(|a, b| a["scene"].as_str().cmp(&b["scene"].as_str()));
    let skipped = page(&f, OWNER, json!({})).await;
    assert_eq!(skipped["items"], json!([]));
    assert!(skipped["cursor"].is_string());

    member_worlds::earlier_worlds(&f, 4).await;
    let empty = page(&f, STRANGER, json!({})).await;
    assert_eq!(empty["items"], json!([]));
    let start = json!({"cursor":empty["cursor"].as_str().expect("four earlier Worlds")});
    assert_eq!(request(&f, OWNER, start.clone()).await.0, StatusCode::BAD_REQUEST);

    let first = page(&f, STRANGER, start).await;
    assert_eq!(first["items"], json!(expected[..5]));
    let next = json!({"cursor":first["cursor"].as_str().expect("fifth ordered scene")});
    assert_eq!(request(&f, OWNER, next.clone()).await.0, StatusCode::BAD_REQUEST);
    let last = page(&f, STRANGER, next.clone()).await;
    assert_eq!(last, json!({"actor":STRANGER,"items":expected[5..]}));

    cutoff::owner_start(&f, "freeze").await;
    assert_eq!(page(&f, STRANGER, next).await, json!({"actor":STRANGER,"items":[]}));
}
