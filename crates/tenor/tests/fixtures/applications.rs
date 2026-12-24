#[path = "reviewers.rs"]
mod reviewers;

use atproto_record::tid::Tid;
use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_applications::NSID;
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{Fixture, GM, MEMBER, OWNER, STRANGER, WORLD, WRITE_MEMBERSHIP, membership, write};

const CHARACTER: &str = "Tamsin of Dunbridge";
const NOTE: &str = "Could Tamsin know who took the banner?";

async fn call(f: &Fixture, method: &str, body: Value, actor: &str) -> Value {
    let (status, reply) = f.post(method, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

async fn configure(f: &Fixture, edit: impl FnOnce(&mut Value)) {
    let current = call(f, MANAGE, json!({"world":WORLD,"action":"get"}), OWNER).await;
    let mut details = current.get("details").expect("current settings").clone();
    edit(&mut details);
    let save = json!({"world":WORLD,"action":"save","op":Tid::new().to_string(),
        "revision":current.get("revision").expect("settings revision"),"details":details});
    call(f, MANAGE, save, OWNER).await;
}

pub(super) async fn recruit(f: &Fixture, policy: &str, label: &str, deadline: Option<&str>) -> Value {
    let mut recruiting = json!({"seats":1,"fields":[
        {"id":"name","label":label,"kind":"short","required":true},
        {"id":"pace","label":"Posting pace","kind":"choice","options":["Daily","Weekly"],"required":true}
    ]});
    if let Some(time) = deadline {
        recruiting
            .as_object_mut()
            .expect("recruiting")
            .insert("closesAt".into(), time.into());
    }
    configure(f, |details| {
        *details = json!({"displayName":"The Reach","joinPolicy":policy,"config":{"recruiting":recruiting}});
    })
    .await;
    call(f, NSID, status(), OWNER)
        .await
        .get_mut("revision")
        .expect("terms revision")
        .take()
}

pub(super) fn submit(revision: &Value) -> Value {
    json!({"world":WORLD,"action":"submit","op":"apply","revision":revision,"answers":[
        {"id":"name","value":[CHARACTER]}, {"id":"pace","value":["Weekly"]}
    ]})
}

pub(super) fn accept(revision: &Value, version: &Value) -> Value {
    json!({"world":WORLD,"action":"accept","op":"approve","revision":revision,"version":version,"member":STRANGER})
}

fn status() -> Value {
    json!({"world":WORLD,"action":"status"})
}

fn list() -> Value {
    json!({"world":WORLD,"action":"list"})
}

/// Catch a shared GM inbox, a plaintext duplicate in receipts, or a stale
/// replay that returns withdrawn answers. Only the two parties see the text.
#[tokio::test]
async fn only_the_owner_and_applicant_see_answers_until_withdrawal() {
    let mut f = Fixture::public().await;
    let revision = recruit(&f, "approval", "Your character", None).await;
    let before = f
        .handle()
        .reader()
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public events");
    let token = f.token(STRANGER, WORLD, NSID);
    assert_eq!(f.post_token(NSID, status(), &token).await.0, StatusCode::OK);
    let apply = submit(&revision);
    assert_eq!(f.post_token(NSID, apply.clone(), &token).await.0, StatusCode::FORBIDDEN);
    let sent = call(&f, NSID, apply.clone(), STRANGER).await;
    let version = &sent["applications"][0]["version"];
    assert_eq!(f.post(NSID, list(), GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, NSID, status(), GM).await["applications"], json!([]));
    assert_eq!(
        call(&f, NSID, list(), OWNER).await["applications"][0]["answers"],
        apply["answers"]
    );
    let revise = json!({"world":WORLD,"action":"revise","member":STRANGER,"version":version,"op":"ask","note":NOTE});
    assert_eq!(f.post(NSID, revise.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let response = call(&f, NSID, revise, OWNER).await;
    for row in f
        .handle()
        .reader()
        .scan(b"", None, usize::MAX)
        .await
        .expect("shard records")
    {
        for bytes in <[_; 2]>::from(row) {
            for private in [CHARACTER, NOTE] {
                assert!(!bytes.windows(private.len()).any(|window| window == private.as_bytes()));
            }
        }
    }
    f.reopen().await;
    assert_eq!(
        call(&f, NSID, status(), STRANGER).await["applications"][0]["note"],
        NOTE
    );
    let version = &response["applications"][0]["version"];
    let withdraw = json!({"world":WORLD,"action":"withdraw","op":"cancel","version":version});
    call(&f, NSID, withdraw, STRANGER).await;
    assert_eq!(call(&f, NSID, list(), OWNER).await["applications"], json!([]));
    assert_eq!(
        f.post(NSID, accept(&revision, version), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let retry = call(&f, NSID, apply, STRANGER).await;
    let decision = &retry["applications"][0];
    assert_eq!(decision["status"], "withdrawn");
    assert!(decision.get("answers").is_none() && decision.get("note").is_none());
    assert_eq!(
        f.handle()
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("public events"),
        before
    );
}

/// Accepting by DID alone could grant membership after either party changed
/// the terms, or resurrect an ordinary membership after it was removed.
#[tokio::test]
async fn approval_requires_the_current_form_and_exact_submission() {
    let mut f = Fixture::public().await;
    let old = recruit(&f, "approval", "Original name", None).await;
    let mut apply = submit(&old);
    let first = call(&f, NSID, apply.clone(), STRANGER).await;
    let original = &first["applications"][0]["version"];
    let current = recruit(&f, "approval", "New name", None).await;
    let listed = call(&f, NSID, list(), OWNER).await;
    assert_eq!(listed["applications"][0]["fields"][0]["label"], "Original name");
    assert_eq!(
        f.post(NSID, accept(&current, original), OWNER).await.0,
        StatusCode::CONFLICT
    );
    apply["version"] = original.clone();
    apply["revision"] = current.clone();
    assert_eq!(f.post(NSID, apply.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    apply["op"] = "edit".into();
    let edited = call(&f, NSID, apply, STRANGER).await;
    assert_eq!(
        f.post(NSID, accept(&current, original), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let approve = accept(&current, &edited["applications"][0]["version"]);
    let reply = call(&f, NSID, approve.clone(), OWNER).await;
    assert_eq!(reply["applications"][0]["status"], "accepted");
    assert!(reply["applications"][0].get("answers").is_none());
    assert_eq!(reply["remaining"], 0);
    let membership = call(&f, MEMBERSHIP, status(), STRANGER).await;
    assert_eq!(membership["status"], "member");
    let leave = json!({"world":WORLD,"action":"leave","op":"leave","revision":membership["revision"]});
    call(&f, MEMBERSHIP, leave, STRANGER).await;
    f.reopen().await;
    call(&f, NSID, approve, OWNER).await;
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "outside");
}

/// Hashing every setting would discard pending applications on a new theme.
/// Forgetting one term could admit someone to rules they never agreed to.
#[tokio::test]
async fn only_changes_to_what_the_applicant_agreed_to_need_a_new_application() {
    let f = Fixture::public().await;
    let agreed = recruit(&f, "approval", "Your character", None).await;
    let sent = call(&f, NSID, submit(&agreed), STRANGER).await;
    let version = &sent["applications"][0]["version"];
    for (term, value) in [
        ("/config/rules", json!("No killing without asking")),
        ("/config/pace", json!("Daily")),
        ("/config/postLength", json!("Long")),
        ("/config/content", json!(["War"])),
        ("/config/offScreen", json!(["Torture"])),
        ("/config/never", json!(["Harm to children"])),
        ("/config/recruiting/title", json!("Sailors wanted")),
        ("/config/recruiting/notice", json!("Adults only")),
        ("/config/recruiting/fields/0/label", json!("Your real name")),
    ] {
        let (parent, key) = term.rsplit_once('/').expect("setting path");
        let mut before = Value::Null;
        configure(&f, |details| {
            before = details.clone();
            details.pointer_mut(parent).expect("settings group")[key] = value;
        })
        .await;
        let changed = call(&f, NSID, list(), OWNER).await["revision"].take();
        for revision in [&agreed, &changed] {
            let (status, reply) = f.post(NSID, accept(revision, version), OWNER).await;
            assert_eq!(status, StatusCode::CONFLICT, "{term}: {reply}");
        }
        configure(&f, |details| *details = before).await;
    }
    configure(&f, |details| {
        details["displayName"] = "The Long Reach".into();
        details["description"] = "A border on fire.".into();
        details["config"]["theme"] = json!({"preset":"ashfall"});
        details["config"]["tags"] = json!(["fantasy"]);
        details["config"]["recruiting"]["seats"] = 2.into();
    })
    .await;
    // The owner and applicant had this revision before the unrelated edit.
    let reply = call(&f, NSID, accept(&agreed, version), OWNER).await;
    assert_eq!(reply["applications"][0]["status"], "accepted");
    assert_eq!(reply["remaining"], 1);
}

/// Applying the intake deadline to reviews would strand everyone who applied
/// on time. Ignoring it for applicants would let them apply or edit late.
#[tokio::test]
async fn a_deadline_stops_new_applications_but_not_their_review() {
    let f = Fixture::public().await;
    let past = Some("2020-01-01T00:00:00Z");
    let revision = recruit(&f, "approval", "Your character", past).await;
    assert_eq!(f.post(NSID, submit(&revision), STRANGER).await.0, StatusCode::CONFLICT);
    recruit(&f, "approval", "Your character", None).await;
    let sent = call(&f, NSID, submit(&revision), STRANGER).await;
    recruit(&f, "approval", "Your character", past).await;

    let mut edit = submit(&revision);
    edit["op"] = "edit".into();
    edit["version"] = sent["applications"][0]["version"].clone();
    assert_eq!(call(&f, NSID, status(), STRANGER).await["closed"], true);
    assert_eq!(f.post(NSID, edit.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, NSID, list(), OWNER).await["closed"], false);

    // The request reopens only this application, not the whole form.
    let ask =
        json!({"world":WORLD,"action":"revise","op":"ask","member":STRANGER,"version":edit["version"],"note":NOTE});
    let asked = call(&f, NSID, ask, OWNER).await;
    assert_eq!(call(&f, NSID, status(), STRANGER).await["closed"], false);
    assert_eq!(
        f.post(NSID, submit(&revision), super::LATE_APPLICANT).await.0,
        StatusCode::CONFLICT
    );
    edit["version"] = asked["applications"][0]["version"].clone();
    let edited = call(&f, NSID, edit, STRANGER).await;
    assert_eq!(edited["closed"], true);

    // A late review still competes with an invitation for the last seat.
    let approve = accept(&revision, &edited["applications"][0]["version"]);
    let invite = json!({"world":WORLD,"op":"invite","action":"invite","member":"did:plc:other"});
    let invited = call(&f, MEMBERSHIP, invite, OWNER).await;
    assert_eq!(call(&f, NSID, list(), OWNER).await["closed"], true);
    assert_eq!(f.post(NSID, approve.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let cancel = json!({"world":WORLD,"op":"cancel","action":"cancel","member":"did:plc:other",
        "revision":invited["invitations"][0]["revision"]});
    call(&f, MEMBERSHIP, cancel, OWNER).await;
    assert_eq!(f.post(NSID, approve.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let reply = call(&f, NSID, approve, OWNER).await;
    assert_eq!(reply["applications"][0]["status"], "accepted");
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "member");
}

/// A guessed World DID, an expired offer or a reserved seat must not turn a
/// public profile into an unconditional invitation. A live open place can.
#[tokio::test]
async fn open_join_obeys_privacy_deadlines_and_outstanding_invitations() {
    let private = Fixture::with_scene_policy(true).await;
    assert_eq!(private.post(NSID, status(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let f = Fixture::public().await;
    let join = |revision: &Value| json!({"world":WORLD,"op":"join","action":"join","revision":revision});
    let expired = recruit(&f, "open", "Name", Some("2020-01-01T00:00:00Z")).await;
    assert_eq!(f.post(NSID, join(&expired), STRANGER).await.0, StatusCode::CONFLICT);
    let current = recruit(&f, "open", "Name", None).await;
    let invite = json!({"world":WORLD,"op":"invite","action":"invite","member":"did:plc:other"});
    let invited = call(&f, MEMBERSHIP, invite, OWNER).await;
    assert_eq!(f.post(NSID, join(&current), STRANGER).await.0, StatusCode::CONFLICT);
    let cancel = json!({"world":WORLD,"op":"cancel","action":"cancel","member":"did:plc:other",
        "revision":invited["invitations"][0]["revision"]});
    call(&f, MEMBERSHIP, cancel, OWNER).await;
    let joined = call(&f, NSID, join(&current), STRANGER).await;
    assert_eq!(joined["member"], true);
    assert_eq!(joined["closed"], true);
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "member");
}

/// Concurrent sign-ups must compete on the writer. Counting only committed
/// records outside the transaction could admit two players to one seat.
#[tokio::test]
async fn only_one_player_gets_the_last_place() {
    let f = Fixture::public().await;
    let mut remove = write(WRITE_MEMBERSHIP, MEMBER, &membership(MEMBER, &["member"]));
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    let revision = recruit(&f, "open", "Name", None).await;
    let join = json!({"world":WORLD,"action":"join","op":"join","revision":revision});
    let (a, b) = tokio::join!(f.post(NSID, join.clone(), MEMBER), f.post(NSID, join, STRANGER));
    let mut outcomes = [a.0, b.0];
    outcomes.sort_unstable();
    assert_eq!(outcomes, [StatusCode::OK, StatusCode::CONFLICT]);
    let roster = call(&f, MEMBERSHIP, status(), OWNER).await;
    assert_eq!(roster["members"].as_array().expect("ordinary members").len(), 1);
}

/// The owner's identity alone cannot reopen an inbox after the owner role
/// is revoked. Neither a fresh token nor a pending application replaces it.
#[tokio::test]
async fn authority_to_review_is_checked_on_every_read_and_decision() {
    let f = Fixture::public().await;
    let revision = recruit(&f, "approval", "Your character", None).await;
    let mut invalid = submit(&revision);
    invalid["answers"][1]["value"] = json!(["Not offered"]);
    assert_eq!(f.post(NSID, invalid, STRANGER).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&f, NSID, list(), OWNER).await["applications"], json!([]));
    let sent = call(&f, NSID, submit(&revision), STRANGER).await;
    let approve = accept(&revision, &sent["applications"][0]["version"]);
    let token = f.token(OWNER, WORLD, NSID);
    let mut revoke = write(WRITE_MEMBERSHIP, OWNER, &membership(OWNER, &["gm"]));
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;
    assert_eq!(f.post_token(NSID, approve, &token).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, list(), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "outside");
}

/// Ordinary removal is not a ban. A retry must not restore membership,
/// but a fresh join is subject to the same current policy as anyone else's.
#[tokio::test]
async fn rejoining_an_open_world_after_removal_requires_a_new_intent() {
    let f = Fixture::public().await;
    let current = recruit(&f, "open", "Name", None).await;
    let mut join = json!({"world":WORLD,"action":"join","op":"join","revision":current});
    call(&f, NSID, join.clone(), STRANGER).await;
    let member = call(&f, MEMBERSHIP, status(), STRANGER).await;
    let remove = json!({"world":WORLD,"action":"remove","op":"remove","member":STRANGER,"revision":member["revision"]});
    call(&f, MEMBERSHIP, remove, OWNER).await;
    assert_eq!(call(&f, NSID, join.clone(), STRANGER).await["member"], false);
    join["op"] = "rejoin".into();
    assert_eq!(call(&f, NSID, join, STRANGER).await["member"], true);
}

/// Generic writes bypass the invitation endpoint. Forgetting them could
/// let an old review approve someone the owner has since granted and removed.
#[tokio::test]
async fn a_generic_membership_change_supersedes_an_old_application() {
    let f = Fixture::public().await;
    let revision = recruit(&f, "approval", "Your character", None).await;
    let sent = call(&f, NSID, submit(&revision), STRANGER).await;
    let approve = accept(&revision, &sent["applications"][0]["version"]);
    let mut grant = write(WRITE_MEMBERSHIP, STRANGER, &membership(STRANGER, &["gm"]));
    f.admin(vec![grant.clone()]).await;
    grant.action = OpAction::Delete;
    grant.value = None;
    f.admin(vec![grant]).await;
    assert_eq!(f.post(NSID, approve, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, NSID, list(), OWNER).await["applications"], json!([]));
}

/// Counting only applications or confirmed members could double-book the last
/// place. An earlier invitation reserves that place and remains usable.
#[tokio::test]
async fn an_existing_invitation_occupies_a_seat_before_and_after_acceptance() {
    let f = Fixture::public().await;
    let invite = json!({"world":WORLD,"action":"invite","op":"invite","member":STRANGER});
    let offer = call(&f, MEMBERSHIP, invite, OWNER).await;
    let invited = call(&f, NSID, status(), STRANGER).await;
    assert_eq!(invited.get("invited"), Some(&json!(true)));
    assert_ne!(call(&f, NSID, status(), OWNER).await.get("invited"), Some(&json!(true)));
    recruit(&f, "approval", "Your character", None).await;
    let extra = json!({"world":WORLD,"action":"invite","op":"extra","member":"did:plc:other"});
    assert_eq!(f.post(MEMBERSHIP, extra.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let accept = json!({"world":WORLD,"action":"accept","op":"join","revision":offer["invitations"][0]["revision"]});
    let joined = call(&f, MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(joined["status"], "member");
    assert_ne!(
        call(&f, NSID, status(), STRANGER).await.get("invited"),
        Some(&json!(true))
    );
    assert_eq!(f.post(MEMBERSHIP, extra, OWNER).await.0, StatusCode::CONFLICT);
}
