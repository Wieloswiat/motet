use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_tenor::spaces::WORLD_MEMBER_ROLE;
use serde_json::{Value, json};

use super::super::LATE_APPLICANT as REVIEWER;
use super::{
    Fixture, GM, MEMBER, MEMBERSHIP, NOTE, NSID, OWNER, STRANGER, WORLD, WRITE_MEMBERSHIP, accept, call, configure,
    list, membership, recruit, status, submit, write,
};

async fn setup() -> (Fixture, Value, Value) {
    let f = Fixture::public().await;
    let revision = recruit(&f, "approval", "Your character", None).await;
    configure(&f, |details| {
        let call = details
            .pointer_mut("/config/recruiting")
            .and_then(Value::as_object_mut)
            .expect("recruiting settings");
        call.insert("seats".into(), 3.into());
    })
    .await;
    let invite = json!({"world":WORLD,"action":"invite","member":REVIEWER,"op":"invite"});
    let offer = call(&f, MEMBERSHIP, invite, OWNER).await;
    let invite_revision = offer.pointer("/invitations/0/revision").expect("reviewer invitation");
    let join = json!({"world":WORLD,"action":"accept","revision":invite_revision,"op":"join"});
    let member = call(&f, MEMBERSHIP, join, REVIEWER).await;
    let membership = member.get("revision").expect("ordinary membership revision");
    let appoint = json!({"world":WORLD,"action":"appoint","member":REVIEWER,"revision":membership,"op":"appoint"});
    (f, revision, appoint)
}

fn shared(revision: &Value, roster: &Value) -> Value {
    let mut application = submit(revision);
    let consent = roster.get("reviewRevision").expect("active reviewer roster");
    application
        .as_object_mut()
        .expect("submission")
        .insert("reviewRevision".into(), consent.clone());
    application
}

fn ask(version: &Value) -> Value {
    json!({"world":WORLD,"action":"revise","member":STRANGER,"version":version,"op":"ask","note":NOTE})
}

/// Adding a reviewer must not expose earlier answers, even to someone who
/// knows their version. A fresh opt-in lets that reviewer admit the player.
#[tokio::test]
async fn appointment_needs_the_applicants_consent_and_grants_only_review() {
    let (mut f, revision, appoint) = setup().await;
    let sent = call(&f, NSID, submit(&revision), STRANGER).await;
    let original = &sent["applications"][0]["version"];
    assert_eq!(f.post(NSID, appoint.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let mut wrong_member = appoint.clone();
    wrong_member["member"] = GM.into();
    assert_eq!(f.post(NSID, wrong_member, OWNER).await.0, StatusCode::CONFLICT);
    let roster = call(&f, NSID, appoint.clone(), OWNER).await;
    assert_eq!(roster["reviewers"][0]["member"], REVIEWER);
    let empty = call(&f, NSID, list(), REVIEWER).await;
    assert_eq!(empty["reviewer"], true);
    assert!(empty.get("reviewers").is_none());
    assert_eq!(empty["applications"], json!([]));
    assert_eq!(f.post(NSID, appoint, REVIEWER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        f.post(NSID, accept(&revision, original), REVIEWER).await.0,
        StatusCode::FORBIDDEN
    );
    let asked = call(&f, NSID, ask(original), OWNER).await;
    assert_eq!(call(&f, NSID, list(), REVIEWER).await["applications"], json!([]));

    let applicant = call(&f, NSID, status(), STRANGER).await;
    assert!(applicant.get("reviewers").is_none());
    let mut edit = shared(&revision, &applicant);
    edit["version"] = asked["applications"][0]["version"].clone();
    edit["op"] = "edit".into();
    let edited = call(&f, NSID, edit, STRANGER).await;
    f.reopen().await;
    assert_eq!(
        call(&f, NSID, list(), REVIEWER).await["applications"],
        edited["applications"]
    );
    assert_eq!(f.post(NSID, list(), GM).await.0, StatusCode::FORBIDDEN);
    let approve = accept(&revision, &edited["applications"][0]["version"]);
    let reply = call(&f, NSID, approve.clone(), REVIEWER).await;
    assert_eq!(reply["applications"], json!([]));
    call(&f, NSID, approve, REVIEWER).await;
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "member");
    assert_eq!(call(&f, MEMBERSHIP, status(), REVIEWER).await["status"], "member");
    let audit = f.audit().await;
    for (action, actor, subject) in [("appoint", OWNER, REVIEWER), ("accept", REVIEWER, WORLD)] {
        let event = format!("{NSID}.{action}");
        let mut records = audit.iter().filter(|row| row["action"] == event);
        let record = records.next().expect("decision audited");
        assert_eq!(record["actor"], actor);
        assert_eq!(record["subject"], format!("at://{subject}"));
        assert!(records.next().is_none());
    }
}

/// Reusing a membership CID as the appointment version could restore old
/// answers or allow a stale owner action to revoke a later appointment.
#[tokio::test]
async fn revocation_rotates_consent_even_without_a_membership_change() {
    let (mut f, revision, mut appoint) = setup().await;
    let first = call(&f, NSID, appoint.clone(), OWNER).await;
    let sent = call(&f, NSID, shared(&revision, &first), STRANGER).await;
    let approve = accept(&revision, &sent["applications"][0]["version"]);
    let token = f.token(REVIEWER, WORLD, NSID);
    let mut revoke = appoint.clone();
    revoke["version"] = first["reviewers"][0]["version"].clone();
    revoke["op"] = "revoke".into();
    revoke["action"] = "revoke".into();
    call(&f, NSID, revoke.clone(), OWNER).await;
    f.reopen().await;
    assert_eq!(
        f.post_token(NSID, approve.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(call(&f, NSID, appoint.clone(), OWNER).await["reviewers"], json!([]));
    assert_eq!(f.post(NSID, list(), REVIEWER).await.0, StatusCode::FORBIDDEN);
    appoint["op"] = "again".into();
    let second = call(&f, NSID, appoint, OWNER).await;
    revoke["op"] = "stale".into();
    assert_eq!(f.post(NSID, revoke, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, NSID, list(), REVIEWER).await["applications"], json!([]));
    assert_eq!(f.post(NSID, approve, REVIEWER).await.0, StatusCode::FORBIDDEN);
    let mut edit = shared(&revision, &first);
    edit["op"] = "edit".into();
    edit["version"] = sent["applications"][0]["version"].clone();
    assert_eq!(f.post(NSID, edit.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    assert_eq!(
        call(&f, NSID, status(), STRANGER).await["applications"],
        sent["applications"]
    );
    edit["reviewRevision"] = second["reviewRevision"].clone();
    let accepted_edit = call(&f, NSID, edit, STRANGER).await;
    assert_eq!(
        call(&f, NSID, list(), REVIEWER).await["applications"],
        accepted_edit["applications"]
    );
}

/// A stored decision receipt must not return a later owner-only submission
/// or a terminal note to the reviewer who requested changes.
#[tokio::test]
async fn resubmission_can_narrow_the_audience_and_closes_the_retry_path() {
    let (f, revision, appoint) = setup().await;
    let roster = call(&f, NSID, appoint, OWNER).await;
    let sent = call(&f, NSID, shared(&revision, &roster), STRANGER).await;
    let request = ask(&sent["applications"][0]["version"]);
    let asked = call(&f, NSID, request.clone(), REVIEWER).await;
    assert_eq!(asked["applications"][0]["note"], NOTE);
    let mut edit = submit(&revision);
    edit["op"] = "private".into();
    edit["version"] = asked["applications"][0]["version"].clone();
    let private = call(&f, NSID, edit, STRANGER).await;
    assert_eq!(
        call(&f, NSID, request.clone(), REVIEWER).await["applications"],
        json!([])
    );
    let decline = json!({"world":WORLD,"action":"decline","member":STRANGER,"op":"decline",
        "version":private["applications"][0]["version"],"note":"For the applicant only"});
    call(&f, NSID, decline, OWNER).await;
    assert_eq!(call(&f, NSID, request, REVIEWER).await["applications"], json!([]));
}

/// A generic Space write can recreate a membership byte for byte. Checking
/// only its CID could revive the old appointment and disclose the inbox.
#[tokio::test]
async fn recreating_the_same_membership_does_not_restore_review() {
    let (f, revision, mut second) = setup().await;
    let mut member = write(WRITE_MEMBERSHIP, MEMBER, &membership(MEMBER, &[WORLD_MEMBER_ROLE]));
    member.action = OpAction::Update;
    f.admin(vec![member.clone()]).await;
    let pin = call(&f, MEMBERSHIP, status(), MEMBER).await;
    let appoint = json!({"world":WORLD,"action":"appoint","member":MEMBER,"revision":pin["revision"],"op":"appoint"});
    let roster = call(&f, NSID, appoint, OWNER).await;
    let sent = call(&f, NSID, shared(&revision, &roster), STRANGER).await;
    // Adding a second reviewer must not transfer the existing consent.
    second["op"] = "second".into();
    call(&f, NSID, second, OWNER).await;
    call(&f, NSID, ask(&sent["applications"][0]["version"]), OWNER).await;
    assert_eq!(call(&f, NSID, list(), MEMBER).await["applications"][0]["note"], NOTE);
    assert_eq!(call(&f, NSID, list(), REVIEWER).await["applications"], json!([]));
    let mut remove = member.clone();
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    member.action = OpAction::Create;
    f.admin(vec![member]).await;
    assert_eq!(call(&f, MEMBERSHIP, status(), MEMBER).await, pin);
    assert_eq!(f.post(NSID, list(), MEMBER).await.0, StatusCode::FORBIDDEN);
    let remaining = call(&f, NSID, list(), OWNER).await;
    assert_eq!(remaining["reviewers"].as_array().expect("appointments").len(), 1);
    assert_eq!(remaining["reviewers"][0]["member"], REVIEWER);
}

/// Even an appointed reviewer with a fresh token cannot use a withdrawn
/// owner grant as permanent authority to read or admit players.
#[tokio::test]
async fn delegated_review_still_requires_the_owners_current_authority() {
    let (f, revision, appoint) = setup().await;
    let roster = call(&f, NSID, appoint.clone(), OWNER).await;
    let sent = call(&f, NSID, shared(&revision, &roster), STRANGER).await;
    let approve = accept(&revision, &sent["applications"][0]["version"]);
    let mut revoke = write(WRITE_MEMBERSHIP, OWNER, &membership(OWNER, &["gm"]));
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;
    assert_eq!(f.post(NSID, appoint, OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, list(), REVIEWER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, approve, REVIEWER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, MEMBERSHIP, status(), STRANGER).await["status"], "outside");
}
