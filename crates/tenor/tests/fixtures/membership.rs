use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_rules::Did;
use motet_tenor::{spaces, store::keys};
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, MarkAuditSpaceDeleted, OPEN, OPEN_MEMBERS, OWNER, STRANGER, WORLD, WRITE_MEMBERSHIP,
    membership, private_input, write,
};

const METHOD: &str = "at.motet.pilot.play.membership";

fn invite(op: &str) -> Value {
    json!({"world":WORLD,"action":"invite","member":STRANGER,"op":op})
}

fn respond(revision: &Value, action: &str) -> Value {
    json!({"world":WORLD,"action":action,"revision":revision,"op":action})
}

fn remove(revision: &Value) -> Value {
    json!({"world":WORLD,"action":"remove","member":STRANGER,"revision":revision,"op":"remove"})
}

async fn succeed(f: &Fixture, body: Value, actor: &str) -> Value {
    let (status, response) = f.post(METHOD, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    response
}

async fn status(f: &Fixture, actor: &str) -> Value {
    succeed(f, json!({"world":WORLD,"action":"status"}), actor).await
}

/// Even an owner status token cannot be replayed as a mutation. A missing
/// audience, recipient, or role check could admit a different account.
#[tokio::test]
async fn only_the_owner_can_invite_and_only_the_recipient_can_join() {
    let f = Fixture::new().await;
    let token = f.token(OWNER, WORLD, METHOD);
    let read = json!({"world":WORLD,"action":"status"});
    assert_eq!(f.post_token(METHOD, read, &token).await.0, StatusCode::OK);
    assert_eq!(
        f.post_token(METHOD, invite("replayed"), &token).await.0,
        StatusCode::FORBIDDEN
    );
    let wrong = f.token(OWNER, "did:plc:elsewhere", METHOD);
    assert_eq!(
        f.post_token(METHOD, invite("wrong"), &wrong).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(METHOD, invite("gm"), GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(status(&f, STRANGER).await, json!({"status":"outside"}));
    let invited = succeed(&f, invite("first"), OWNER).await;
    let revision = &invited["invitations"][0]["revision"];
    assert_eq!(invited["members"], json!([]));
    assert_eq!(status(&f, GM).await, json!({"status":"member"}));
    assert_eq!(
        status(&f, STRANGER).await,
        json!({"status":"invited","revision":revision})
    );
    let accept = respond(revision, "accept");
    assert_eq!(f.post(METHOD, accept.clone(), MEMBER).await.0, StatusCode::CONFLICT);
    let mut forged = accept.clone();
    forged["member"] = STRANGER.into();
    assert_eq!(f.post(METHOD, forged, MEMBER).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(succeed(&f, accept, STRANGER).await, json!({"status":"member"}));
    let opened = json!({"world":WORLD,"op":"open","title":"Public", "cast":[STRANGER]});
    assert_eq!(f.post(OPEN, opened.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let (_, scene) = f.post(OPEN, opened, OWNER).await;
    let key = scene["scene"].as_str().expect("public scene opened");
    assert_eq!(f.admit(key, STRANGER, "accepted").await["status"], "admitted");
}

/// A delayed response must not consume a replacement invitation. The same
/// operation with a changed target must not become a fresh request on replay.
#[tokio::test]
async fn stale_actions_and_retries_cannot_change_a_newer_invitation() {
    let mut f = Fixture::new().await;
    let first = succeed(&f, invite("first"), OWNER).await;
    let revision = &first["invitations"][0]["revision"];
    let mut cancel = respond(revision, "cancel");
    cancel["member"] = STRANGER.into();
    succeed(&f, cancel, OWNER).await;
    f.reopen().await;
    let retried = succeed(&f, invite("first"), OWNER).await;
    assert_eq!(retried["invitations"], json!([]));
    let changed = json!({"world":WORLD,"op":"first","action":"invite","member":"did:plc:other"});
    assert_eq!(f.post(METHOD, changed, OWNER).await.0, StatusCode::CONFLICT);
    let second = succeed(&f, invite("second"), OWNER).await;
    assert_eq!(
        f.post(METHOD, respond(revision, "accept"), STRANGER).await.0,
        StatusCode::CONFLICT
    );
    let decline = respond(&second["invitations"][0]["revision"], "decline");
    assert_eq!(succeed(&f, decline, STRANGER).await, json!({"status":"outside"}));
    assert_eq!(status(&f, OWNER).await["invitations"], json!([]));
    assert_eq!(f.audit().await.len(), 4, "only committed changes are audited");
}

/// Private access must follow current membership rather than a pending invite
/// or a replayed receipt. None of these mutations belongs on the firehose.
#[tokio::test]
async fn guarded_membership_changes_private_reads_and_retries_do_not_restore_access() {
    let mut f = Fixture::with_scene_policy(true).await;
    assert_eq!(f.post(METHOD, invite("off"), OWNER).await.0, StatusCode::FORBIDDEN);
    f.members_play = true;
    let opened = f
        .open_members(private_input("open"), &f.token(OWNER, WORLD, OPEN_MEMBERS))
        .await
        .expect("private scene opens");
    let space = opened["space"].as_str().expect("private scene Space URI");
    let before = f
        .handle()
        .reader()
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("event scan");
    let invited = succeed(&f, invite("invite"), OWNER).await;
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);
    let accept = respond(&invited["invitations"][0]["revision"], "accept");
    succeed(&f, accept.clone(), STRANGER).await;
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
    let roster = status(&f, OWNER).await;
    assert_eq!(roster["invitations"], json!([]));
    assert_eq!(roster["members"][0]["member"], STRANGER);
    assert_eq!(
        f.post(METHOD, remove(&json!("stale")), OWNER).await.0,
        StatusCode::CONFLICT
    );
    succeed(&f, remove(&roster["members"][0]["revision"]), OWNER).await;
    f.reopen().await;
    assert_eq!(succeed(&f, accept, STRANGER).await, json!({"status":"outside"}));
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        f.handle()
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("event scan"),
        before
    );
}

/// The owner's authority can disappear before the recipient accepts. Checking
/// it only at invitation time would grant access after its revocation.
#[tokio::test]
async fn an_old_invitation_cannot_outlive_the_owner_grant() {
    let f = Fixture::new().await;
    let invited = succeed(&f, invite("invite"), OWNER).await;
    let accept = respond(&invited["invitations"][0]["revision"], "accept");
    let mut revoke = write(WRITE_MEMBERSHIP, OWNER, &membership(OWNER, &["gm"]));
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;
    assert_eq!(f.post(METHOD, accept, STRANGER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(METHOD, invite("invite"), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(status(&f, STRANGER).await["status"], "invited");
}

/// Auditing must not be a best-effort side effect. A missing GM Space must
/// neither absorb the invitation nor leave a working membership behind.
#[tokio::test]
async fn missing_audit_prevents_acceptance() {
    let f = Fixture::new().await;
    let invited = succeed(&f, invite("invite"), OWNER).await;
    let accept = respond(&invited["invitations"][0]["revision"], "accept");
    let world = Did::new(WORLD);
    f.handle()
        .run(MarkAuditSpaceDeleted(world.clone()))
        .await
        .expect("writer response")
        .expect("GM Space retired");
    assert!(!f.post(METHOD, accept, STRANGER).await.0.is_success());
    assert_eq!(status(&f, STRANGER).await["status"], "invited");
    assert_eq!(
        spaces::roles(f.handle().reader(), &world, &Did::new(STRANGER))
            .await
            .expect("read signed membership"),
        Vec::<String>::new()
    );
}

/// Generic membership edits participate in revocation too. Forgetting the
/// pending invitation would let a removed GM immediately readmit themselves.
#[tokio::test]
async fn generic_grant_and_removal_retire_an_outstanding_invitation() {
    let f = Fixture::new().await;
    let invited = succeed(&f, invite("before-generic"), OWNER).await;
    let mut grant = write(WRITE_MEMBERSHIP, STRANGER, &membership(STRANGER, &["gm"]));
    f.admin(vec![grant.clone()]).await;
    let world = Did::new(WORLD);
    let members = spaces::world_space(&world, spaces::MEMBERS).expect("members Space");
    let row = spaces::record(f.handle().reader(), &members, WRITE_MEMBERSHIP, STRANGER)
        .await
        .expect("roster read")
        .expect("GM membership");
    assert_eq!(
        f.post(METHOD, remove(&json!(row.cid)), OWNER).await.0,
        StatusCode::CONFLICT
    );
    grant.action = OpAction::Delete;
    grant.value = None;
    f.admin(vec![grant]).await;
    let stale = respond(&invited["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(METHOD, stale, STRANGER).await.0, StatusCode::CONFLICT);
    assert_eq!(status(&f, STRANGER).await, json!({"status":"outside"}));
}

/// The ordinary role name alone does not ensure ordinary privileges. Catch a
/// delayed join that would silently grant the power to open scenes.
#[tokio::test]
async fn changing_the_role_after_inviting_cannot_promote_the_recipient() {
    let f = Fixture::new().await;
    let invited = succeed(&f, invite("ordinary"), OWNER).await;
    f.grant_open(spaces::WORLD_MEMBER_ROLE).await;
    let accept = respond(&invited["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(METHOD, accept, STRANGER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(status(&f, STRANGER).await["status"], "invited");
}
