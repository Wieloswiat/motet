use atproto_identity::key::{KeyType, generate_key, to_public};
use atproto_space::SpaceUri;
use atproto_space::credential::{DELEGATION_TOKEN_TTL_SECS, create_delegation_token};
use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_net::identity::DidResolver;
use motet_rules::Did;
use motet_tenor::spaces::credentials::{self, MintRequest};
use motet_tenor::{spaces, store::keys};
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, MarkAuditSpaceDeleted, OPEN, OPEN_MEMBERS, OWNER, STRANGER, WORLD, WRITE_MEMBERSHIP,
    membership, private_input, write,
};

const METHOD: &str = "at.motet.pilot.play.membership";

pub(super) fn invite(op: &str) -> Value {
    json!({"world":WORLD,"action":"invite","member":STRANGER,"op":op})
}

pub(super) fn private(mut body: Value) -> Value {
    body.as_object_mut()
        .expect("membership request")
        .insert("membersOnly".into(), true.into());
    body
}

pub(super) fn respond(revision: &Value, action: &str) -> Value {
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

/// Inviting before counting pending offers can promise the same last place
/// twice. The second player would get an invitation they could not accept.
#[tokio::test]
async fn outstanding_invitations_reserve_the_last_place_even_without_a_seat_limit() {
    let f = Fixture::public().await;
    succeed(&f, invite("last"), OWNER).await;
    let members = (0..99)
        .map(|n| {
            let did = format!("did:web:member{n}.test");
            write(WRITE_MEMBERSHIP, &did, &membership(&did, &[spaces::WORLD_MEMBER_ROLE]))
        })
        .collect();
    f.admin(members).await;
    let offer = status(&f, OWNER).await;
    let extra = json!({"world":WORLD, "action":"invite", "member":super::LATE_APPLICANT, "op":"extra"});
    assert_eq!(f.post(METHOD, extra, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(status(&f, OWNER).await, offer);
    let accepted = succeed(&f, respond(&offer["invitations"][0]["revision"], "accept"), STRANGER).await;
    assert_eq!(accepted["status"], "member");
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
    assert_eq!(status(&f, GM).await, json!({"status":"member","membersOnly":false}));
    assert_eq!(
        status(&f, STRANGER).await,
        json!({"status":"invited","revision":revision,"membersOnly":false})
    );
    let accept = respond(revision, "accept");
    assert_eq!(f.post(METHOD, accept.clone(), MEMBER).await.0, StatusCode::CONFLICT);
    let mut forged = accept.clone();
    forged["member"] = STRANGER.into();
    assert_eq!(f.post(METHOD, forged, MEMBER).await.0, StatusCode::BAD_REQUEST);
    let joined = succeed(&f, accept, STRANGER).await;
    assert_eq!(joined["status"], "member");
    assert_eq!(joined["revision"], status(&f, OWNER).await["members"][0]["revision"]);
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

/// A stale picker can name an invitee or a former player without a character.
/// Neither can join a new cast, but their departure must not strand an opening receipt.
#[tokio::test]
async fn only_current_players_can_join_a_new_private_cast() {
    let f = super::private_admission::members_play().await;
    let offer = succeed(&f, invite("invite"), OWNER).await;
    let mut open = private_input("start");
    open["cast"] = json!([STRANGER]);
    let world = Did::new(WORLD);
    let reader = f.handle().reader();
    let before = spaces::list_spaces(reader, &world).await.unwrap().len();
    let (status, refused) = f.post(OPEN_MEMBERS, open.clone(), OWNER).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(spaces::list_spaces(reader, &world).await.unwrap().len(), before);

    let accept = respond(&offer["invitations"][0]["revision"], "accept");
    let joined = succeed(&f, accept, STRANGER).await;
    let scene = super::turns::succeed(&f, OPEN_MEMBERS, open.clone(), OWNER).await;
    let space = scene["space"].as_str().unwrap();
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
    succeed(&f, respond(&joined["revision"], "leave"), STRANGER).await;
    assert_eq!(
        super::turns::succeed(&f, OPEN_MEMBERS, open.clone(), OWNER).await,
        scene
    );
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);

    open["op"] = "next".into();
    open["turnDays"] = 3.into();
    assert_eq!(f.post(OPEN_MEMBERS, open, OWNER).await, (status, refused));
    assert_eq!(spaces::list_spaces(reader, &world).await.unwrap().len(), before + 1);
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
    assert_eq!(status(&f, STRANGER).await["membersOnly"], true);
    assert_eq!(succeed(&f, accept.clone(), STRANGER).await["membersOnly"], true);
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
    let roster = status(&f, OWNER).await;
    assert_eq!(roster["membersOnly"], true);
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

/// A delayed request from a public tab must not become a private invitation.
/// Neither an old receipt nor changing its audience can reveal a new roster.
#[tokio::test]
async fn conversion_rejects_stale_invites_and_new_audiences_for_old_receipts() {
    let mut f = Fixture::public().await;
    let read = json!({"world":WORLD,"action":"status"});
    assert_eq!(succeed(&f, private(read.clone()), OWNER).await["membersOnly"], false);
    assert_eq!(
        f.post(METHOD, private(invite("premature")), OWNER).await.0,
        StatusCode::FORBIDDEN
    );
    let old = invite("old");
    let offer = succeed(&f, old.clone(), OWNER).await;
    let decline = respond(&offer["invitations"][0]["revision"], "decline");
    succeed(&f, decline, STRANGER).await;
    super::conversion::convert(&mut f).await;
    let mut stale = invite("not-sent");
    stale["membersOnly"] = false.into();
    for input in [stale, invite("legacy"), old.clone(), read.clone()] {
        let (code, response) = f.post(METHOD, input, OWNER).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert!(response.get("members").is_none());
    }
    let pending = succeed(&f, private(invite("current")), OWNER).await;
    f.reopen().await;
    assert_eq!(f.post(METHOD, private(old), OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(succeed(&f, private(read), OWNER).await, pending);
}

/// Even the recipient of a private invitation needs an explicit private
/// choice. Replaying a join or leave must not undo the later membership.
#[tokio::test]
async fn converted_membership_replays_return_only_the_current_private_relationship() {
    let mut f = Fixture::public().await;
    super::conversion::convert(&mut f).await;
    let read = json!({"world":WORLD,"action":"status"});
    let offer = succeed(&f, private(invite("first")), OWNER).await;
    let accept = respond(&offer["invitations"][0]["revision"], "accept");
    for input in [read.clone(), accept.clone()] {
        let (code, response) = f.post(METHOD, input, STRANGER).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert!(response.get("revision").is_none());
    }
    assert_eq!(succeed(&f, private(read), STRANGER).await["status"], "invited");
    let joined = succeed(&f, private(accept.clone()), STRANGER).await;
    let leave = respond(&joined["revision"], "leave");
    assert_eq!(f.post(METHOD, leave.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let outside = succeed(&f, private(leave.clone()), STRANGER).await;
    assert_eq!(outside, json!({"status":"outside"}));
    assert_eq!(succeed(&f, private(accept.clone()), STRANGER).await, outside);
    let second = succeed(&f, private(invite("again")), OWNER).await;
    let mut rejoin = respond(&second["invitations"][0]["revision"], "accept");
    rejoin["op"] = "rejoin".into();
    let current = succeed(&f, private(rejoin), STRANGER).await;
    assert_eq!(current["status"], "member");
    assert_ne!(joined["revision"], current["revision"]);
    for input in [leave, accept] {
        assert_eq!(f.post(METHOD, input.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
        assert_eq!(succeed(&f, private(input), STRANGER).await, current);
    }
}

async fn mint_reader(f: &Fixture, space: &SpaceUri) -> String {
    let delegation =
        create_delegation_token(STRANGER, space, &f.signing, DELEGATION_TOKEN_TTL_SECS).expect("PDS signs delegation");
    let holder = generate_key(KeyType::P256Private).expect("reader key");
    let resolver = DidResolver::new(f.fetcher.clone(), f.plc.origin());
    let request = MintRequest {
        space: space.clone(),
        credential_key: to_public(&holder).expect("public key").to_string(),
        delegation_token: Some(delegation),
        client_attestation: None,
        notify: None,
    };
    let prepared = credentials::prepare_mint(f.handle().reader(), &resolver, &f.fetcher, request)
        .await
        .expect("valid delegation");
    credentials::authorize_sync(f.handle(), &f.fetcher, prepared)
        .await
        .expect("writer response")
        .expect("current member can read")
        .claims
        .jti
}

/// Only the exact ordinary membership can be surrendered. A stale operation
/// must neither eject another player nor undo a later rejoin after replay.
#[tokio::test]
async fn leaving_revokes_private_access_without_touching_a_replacement_membership() {
    let mut f = Fixture::with_scene_policy(true).await;
    f.members_play = true;
    let opened = f
        .open_members(private_input("open"), &f.token(OWNER, WORLD, OPEN_MEMBERS))
        .await
        .expect("private scene opens");
    let space = opened["space"].as_str().expect("private scene Space URI");
    let invited = succeed(&f, invite("first"), OWNER).await;
    let first = respond(&invited["invitations"][0]["revision"], "accept");
    let joined = succeed(&f, first, STRANGER).await;
    let scene = SpaceUri::parse(space).expect("private scene");
    let credential = mint_reader(&f, &scene).await;
    let leave = respond(&joined["revision"], "leave");
    let mut forged = leave.clone();
    forged["member"] = STRANGER.into();
    assert_eq!(f.post(METHOD, forged, MEMBER).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(f.post(METHOD, leave.clone(), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
    assert_eq!(succeed(&f, leave.clone(), STRANGER).await, json!({"status":"outside"}));
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);
    let invited = succeed(&f, invite("second"), OWNER).await;
    let mut second = respond(&invited["invitations"][0]["revision"], "accept");
    second["op"] = "rejoin".into();
    let rejoined = succeed(&f, second, STRANGER).await;
    assert_ne!(joined["revision"], rejoined["revision"]);
    f.reopen().await;
    assert!(
        credentials::issued(f.handle().reader(), &scene, &credential)
            .await
            .expect("credential ledger")
            .expect("original credential")
            .revoked,
        "rejoining must not restore a previous reader credential"
    );
    assert_eq!(succeed(&f, leave.clone(), STRANGER).await, rejoined);
    let mut stale = leave;
    stale["op"] = "another-tab".into();
    assert_eq!(f.post(METHOD, stale, STRANGER).await.0, StatusCode::CONFLICT);
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
}

/// Even the exact record CID must not turn a privileged role into an
/// ordinary departure or leave a World without its owner.
#[tokio::test]
async fn privileged_accounts_cannot_leave_via_ordinary_membership() {
    let f = Fixture::new().await;
    let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("members Space");
    for (actor, refusal) in [(OWNER, StatusCode::FORBIDDEN), (GM, StatusCode::CONFLICT)] {
        let row = spaces::record(f.handle().reader(), &members, WRITE_MEMBERSHIP, actor)
            .await
            .expect("roster read")
            .expect("privileged membership");
        let leave = respond(&json!(row.cid), "leave");
        assert_eq!(f.post(METHOD, leave, actor).await.0, refusal);
    }
    assert_eq!(status(&f, OWNER).await["status"], "owner");
    assert_eq!(status(&f, GM).await, json!({"status":"member","membersOnly":false}));
}

/// A grant change can make the original member role privileged without changing
/// the membership CID. Don't offer a departure that can no longer be honored.
#[tokio::test]
async fn promoting_the_ordinary_role_withdraws_leave_without_changing_the_membership() {
    let f = Fixture::new().await;
    let invited = succeed(&f, invite("ordinary"), OWNER).await;
    let join = respond(&invited["invitations"][0]["revision"], "accept");
    let joined = succeed(&f, join, STRANGER).await;
    let leave = respond(&joined["revision"], "leave");
    f.grant_open(spaces::WORLD_MEMBER_ROLE).await;
    assert_eq!(
        status(&f, STRANGER).await,
        json!({"status":"member","membersOnly":false})
    );
    assert_eq!(f.post(METHOD, leave, STRANGER).await.0, StatusCode::FORBIDDEN);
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

/// Listing another player's card could imply that they joined. A delayed add or
/// removal must not undo the owner's or player's more recent choice.
#[tokio::test]
async fn only_members_list_their_own_card_and_old_requests_cannot_restore_it() {
    const LIST: &str = "at.motet.pilot.play.manageCharacter";
    let mut f = Fixture::public().await;
    let add = json!({"world":WORLD,"action":"add","author":STRANGER,"rkey":"3jzfcijpj2z2a","op":"list"});
    assert_eq!(f.post(LIST, add.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let offer = succeed(&f, invite("one"), OWNER).await;
    let joined = succeed(&f, respond(&offer["invitations"][0]["revision"], "accept"), STRANGER).await;
    assert_ne!(f.post(LIST, add.clone(), OWNER).await.0, StatusCode::OK);
    let token = f.token(STRANGER, WORLD, LIST);
    let (status, listed) = f.post_token(LIST, add.clone(), &token).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let mut remove = add.clone();
    remove["action"] = "remove".into();
    remove["op"] = "unlist".into();
    remove["swapRecord"] = listed["listingCid"].clone();
    assert_eq!(
        f.post_token(LIST, remove.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(LIST, remove.clone(), GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(LIST, remove.clone(), OWNER).await.0, StatusCode::OK);
    f.reopen().await;
    assert_eq!(f.post(LIST, add.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    let mut again = add;
    again["op"] = "again".into();
    let (status, next) = f.post(LIST, again.clone(), STRANGER).await;
    assert_eq!(status, StatusCode::OK, "{next}");
    assert_ne!(next["listingCid"], listed["listingCid"]);
    assert_eq!(f.post(LIST, remove.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    succeed(&f, respond(&joined["revision"], "leave"), STRANGER).await;
    super::management::archive(&f).await;
    assert_eq!(f.post(LIST, remove.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    remove["swapRecord"] = next["listingCid"].clone();
    assert_eq!(f.post(LIST, remove, STRANGER).await.0, StatusCode::OK);
    let mut fresh = again.clone();
    fresh["op"] = "archived".into();
    fresh["author"] = OWNER.into();
    assert_eq!(f.post(LIST, fresh, OWNER).await.0, StatusCode::CONFLICT);

    let private = Fixture::with_scene_policy(true).await;
    again["author"] = OWNER.into();
    assert_eq!(private.post(LIST, again, OWNER).await.0, StatusCode::FORBIDDEN);
}
