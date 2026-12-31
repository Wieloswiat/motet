use std::sync::atomic::Ordering;

use atproto_identity::key::{KeyType, generate_key, to_public};
use atproto_record::tid::Tid;
use atproto_space::credential::{DELEGATION_TOKEN_TTL_SECS, create_delegation_token};
use atproto_space::http_signature::sign_credential_use;
use atproto_space::kem::encapsulate;
use atproto_space::mac::{ACCEPT_SIGNATURE_HEADER, MacProfile, format_mac_request};
use atproto_space::space_repo::OpAction;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_play_applications::NSID as APPLICATIONS;
use motet_lexicons::at_motet_pilot_play_convertworld::NSID;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_lexicons::at_motet_pilot_play_rosterconsent::NSID as CONSENT;
use motet_rules::world::{Command, Outcome, ReadBack};
use motet_rules::{Cid, Did, OperationId, RecordUri, SceneId, StrongRef};
use motet_tenor::keys::Purpose;
use motet_tenor::shard::Entry;
use motet_tenor::spaces::{self, SpaceWrite};
use motet_tenor::{publication, repo};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{
    Fixture, GM, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SCENE, STRANGER, UpdateMembers, WORLD, WRITE_MEMBERSHIP,
    applications, away, cutoff, gm_roles, invited, membership, memberships, response, roster_consent, turns, write,
};

const KEY: [u8; 32] = [99; 32];

// The shared scene fixture adds nonstandard roles and players. Remove them
// to exercise the supported bootstrap, leaving real prior roster history.
async fn prepare(f: &mut Fixture) {
    f.enable_conversion(KEY);
    let delete = |collection: &str, key: &str| SpaceWrite {
        action: OpAction::Delete,
        collection: collection.into(),
        rkey: key.into(),
        value: None,
        swap: None,
    };
    f.admin(vec![
        delete(WRITE_MEMBERSHIP, GM),
        delete(WRITE_MEMBERSHIP, MEMBER),
        delete(WRITE_MEMBERSHIP, PLAYER),
        delete("group.opensocial.role", "player"),
        delete("group.opensocial.role", "member"),
    ])
    .await;
}

async fn call(f: &Fixture, body: &Value, token: &str, key: [u8; 32]) -> (StatusCode, Value) {
    let request = Request::post(format!("/xrpc/{NSID}"))
        .header("authorization", format!("Bearer {token}"))
        .header("x-motet-conversion", URL_SAFE_NO_PAD.encode(key))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("conversion request");
    response(f.router().oneshot(request).await.expect("infallible router")).await
}

async fn attempt(f: &Fixture, body: &Value) -> (StatusCode, Value) {
    call(f, body, &f.token(OWNER, WORLD, NSID), KEY).await
}

async fn succeed(f: &Fixture, body: &Value) -> Value {
    let (status, reply) = attempt(f, body).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

fn status() -> Value {
    json!({"world":WORLD,"action":"status"})
}

fn start(current: &Value) -> Value {
    json!({"world":WORLD,"action":"start","op":Tid::new().to_string(),"revision":current["revision"]})
}

fn finish(frozen: &Value) -> Value {
    json!({"world":WORLD,"action":"finish","op":frozen["op"],"finalCid":frozen["finalCid"]})
}

pub(super) async fn convert(f: &mut Fixture) {
    prepare(f).await;
    let request = start(&succeed(f, &status()).await);
    let frozen = succeed(f, &request).await;
    assert_eq!(
        succeed(f, &finish(&frozen))
            .await
            .get("phase")
            .expect("completion phase"),
        "membersOnly"
    );
}

/// Neither an arbitrary service nor a stale owner may resume a conversion.
/// Catches key omissions, audience confusion, replay and receipt-only checks.
#[tokio::test]
async fn every_phase_needs_the_appview_and_a_fresh_current_owner() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let query = status();
    let token = f.token(OWNER, WORLD, NSID);
    assert!(!f.post_token(NSID, query.clone(), &token).await.0.is_success());
    assert!(!call(&f, &query, &token, [42; 32]).await.0.is_success());
    for wrong in [
        f.token(OWNER, STRANGER, NSID),
        f.token(OWNER, WORLD, OPEN),
        f.token(STRANGER, WORLD, NSID),
    ] {
        assert!(!call(&f, &query, &wrong, KEY).await.0.is_success());
    }
    let (code, current) = call(&f, &query, &token, KEY).await;
    assert_eq!(code, StatusCode::OK, "{current}");
    let request = start(&current);
    assert!(!call(&f, &request, &token, KEY).await.0.is_success());
    let mut stale = request.clone();
    stale["revision"] = "x".repeat(43).into();
    assert_eq!(attempt(&f, &stale).await.0, StatusCode::CONFLICT);
    assert_eq!(succeed(&f, &query).await, current);
    let frozen = succeed(&f, &request).await;
    let confirm = finish(&frozen);
    assert!(!f.post(NSID, confirm.clone(), OWNER).await.0.is_success());
    assert_eq!(succeed(&f, &query).await, frozen);
    let done = succeed(&f, &confirm).await;
    f.reopen().await;
    assert_eq!(succeed(&f, &confirm).await, done);
    assert_eq!(succeed(&f, &request).await, done);
    let mut demote = write(
        WRITE_MEMBERSHIP,
        OWNER,
        &membership(OWNER, &[spaces::WORLD_MEMBER_ROLE]),
    );
    demote.action = OpAction::Update;
    f.admin(vec![demote]).await;
    for body in [query, request, confirm] {
        assert_eq!(attempt(&f, &body).await.0, StatusCode::FORBIDDEN);
    }
}

/// A role left by an earlier owner might carry private notes or grants.
/// Catches turning on member read across a nonstandard roster.
#[tokio::test]
async fn a_custom_role_added_after_review_stops_the_cutoff() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let request = start(&succeed(&f, &status()).await);
    let role = write(
        "group.opensocial.role",
        "extra",
        &json!({"displayName":"Private notes"}),
    );
    f.admin(vec![role]).await;
    let (code, error) = attempt(&f, &request).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(!error.to_string().contains("Private notes"));
    let (_, roster) = f.post(MEMBERSHIP, status(), OWNER).await;
    assert_eq!(roster["membersOnly"], false);
}

/// A late invitation can block the reviewed start. Cleaning it up must
/// unblock the same request, without letting a replay read a frozen roster.
#[tokio::test]
async fn a_late_invitation_can_be_cancelled_only_before_public_play_closes() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let request = start(&succeed(&f, &status()).await);
    turns::succeed(&f, MEMBERSHIP, memberships::invite("late"), OWNER).await;
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    let read = json!({"world":WORLD,"action":"status","membersOnly":false});
    let roster = turns::succeed(&f, MEMBERSHIP, read.clone(), OWNER).await;
    let cancel = json!({"world":WORLD,"action":"cancel","membersOnly":false,"op":"cancel",
        "member":STRANGER,"revision":roster["invitations"][0]["revision"]});
    let wrong = memberships::private(cancel.clone());
    assert_eq!(f.post(MEMBERSHIP, wrong, OWNER).await.0, StatusCode::FORBIDDEN);
    let cleared = turns::succeed(&f, MEMBERSHIP, cancel.clone(), OWNER).await;
    assert_eq!(cleared["invitations"], json!([]));
    let frozen = succeed(&f, &request).await;
    assert_eq!(frozen["op"], request["op"]);
    for input in [read, cancel] {
        assert_eq!(f.post(MEMBERSHIP, input, OWNER).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(succeed(&f, &finish(&frozen)).await["phase"], "membersOnly");
}

/// An ineligible table stays public. Catches checking only the owner's host,
/// ignoring unanswered invitations or activating after someone loses access.
#[tokio::test]
async fn invitation_and_host_checks_precede_the_freeze_and_activation() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let active = invited::invited(&mut f).await;
    let request = start(&succeed(&f, &status()).await);
    let (code, offer) = f.post(MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    assert_eq!(code, StatusCode::OK, "{offer}");
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(MEMBERSHIP, accept, STRANGER).await.0, StatusCode::OK);
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    roster_consent::accept(&f, STRANGER).await;
    active.store(false, Ordering::SeqCst);
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    active.store(true, Ordering::SeqCst);
    assert_eq!(succeed(&f, &status()).await["phase"], "public");
    let frozen = succeed(&f, &request).await;
    active.store(false, Ordering::SeqCst);
    assert_eq!(attempt(&f, &finish(&frozen)).await.0, StatusCode::CONFLICT);
    f.reopen().await;
    rejects_public_commit(&f).await;
    active.store(true, Ordering::SeqCst);
    assert_eq!(succeed(&f, &status()).await, frozen);
    assert_eq!(succeed(&f, &finish(&frozen)).await["phase"], "membersOnly");
}

/// An owner can restore an identical membership or role without the player.
/// Catches using a past acceptance or the membership CID as permission.
#[tokio::test]
async fn a_restored_membership_cannot_reuse_permission_to_share_the_roster() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    gm_roles::join(&f).await;
    roster_consent::accept(&f, STRANGER).await;
    let request = start(&succeed(&f, &status()).await);
    let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("World roster");
    for (collection, key) in [
        (WRITE_MEMBERSHIP, STRANGER),
        ("group.opensocial.role", spaces::WORLD_MEMBER_ROLE),
    ] {
        let row = spaces::record(f.handle().reader(), &members, collection, key)
            .await
            .expect("roster reads")
            .expect("current authority record");
        let original = atproto_dasl::from_slice_to_json(&row.value).expect("original authority bytes");
        f.admin(vec![SpaceWrite {
            action: OpAction::Delete,
            collection: collection.into(),
            rkey: key.into(),
            value: None,
            swap: Some(row.cid),
        }])
        .await;
        f.reopen().await;
        let query = json!({"world":WORLD,"actor":STRANGER,"action":"status"});
        assert_eq!(f.post(CONSENT, query, STRANGER).await.0, StatusCode::FORBIDDEN);
        f.admin(vec![write(collection, key, &original)]).await;
        f.reopen().await;
        for input in [&status(), &request] {
            let (code, failure) = attempt(&f, input).await;
            assert_eq!(code, StatusCode::CONFLICT);
            assert!(!failure.to_string().contains(STRANGER));
        }
        roster_consent::accept(&f, STRANGER).await;
    }
    let frozen = succeed(&f, &request).await;
    assert_eq!(frozen.get("phase"), Some(&json!("frozen")));
}

/// Membership continues but a public appointment cannot confer private
/// powers. Reusing the old rows would also carry over Away information.
#[tokio::test]
async fn conversion_retires_delegated_duties_and_away_status() {
    use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
    use motet_lexicons::at_motet_pilot_play_memberaway::NSID as AWAY;
    use motet_lexicons::at_motet_pilot_play_memberoverview::NSID as OVERVIEW;

    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let roster = gm_roles::join(&f).await;
    let appoint = gm_roles::set(&roster, "grant", &["scenes", "lore"]);
    turns::succeed(&f, DUTIES, appoint.clone(), OWNER).await;
    let delegated = turns::succeed(
        &f,
        DUTIES,
        json!({"world":WORLD,"membersOnly":false,"action":"status"}),
        STRANGER,
    )
    .await;
    assert_eq!(delegated.get("duties"), Some(&json!(["scenes", "lore"])));
    let away = away::change(&f, STRANGER, "set", "leave").await;
    assert_eq!(away.pointer("/own/did"), Some(&json!(STRANGER)));
    roster_consent::accept(&f, STRANGER).await;
    let request = start(&succeed(&f, &status()).await);
    let frozen = succeed(&f, &request).await;
    succeed(&f, &finish(&frozen)).await;
    f.reopen().await;
    assert!(!f.post(DUTIES, appoint, OWNER).await.0.is_success());
    let table = turns::succeed(&f, OVERVIEW, json!({"world":WORLD}), STRANGER).await;
    assert!(table.get("duties").is_none());
    let list = turns::succeed(&f, AWAY, json!({"world":WORLD,"action":"list"}), OWNER).await;
    assert_eq!(list.get("entries"), Some(&json!([])));
}

/// Conversion cannot hand a player’s saved application answers to a new audience
/// or strand their draft behind private play. Only the player can discard it.
#[tokio::test]
async fn a_draft_blocks_conversion_even_after_approval() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let terms = applications::recruit(&f, "approval", "Your character", None).await;
    let request = start(&succeed(&f, &status()).await);
    let mut submit = applications::submit(&terms);
    submit["keepDraft"] = true.into();
    let (code, sent) = f.post(APPLICATIONS, submit, STRANGER).await;
    assert_eq!(code, StatusCode::OK, "{sent}");
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    let accept = applications::accept(&terms, &sent["applications"][0]["version"]);
    assert_eq!(f.post(APPLICATIONS, accept, OWNER).await.0, StatusCode::OK);
    roster_consent::accept(&f, STRANGER).await;
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    let (_, accepted) = f.post(APPLICATIONS, status(), STRANGER).await;
    assert!(accepted["draft"]["name"].is_string());
    let discard = json!({"world":WORLD,"action":"discardDraft","op":"erase",
        "version":accepted["applications"][0]["version"]});
    assert_eq!(f.post(APPLICATIONS, discard, STRANGER).await.0, StatusCode::OK);
    assert_eq!(succeed(&f, &request).await["phase"], "frozen");
}

// A non-scene write would still change the public head checked by the AppView.
async fn rejects_public_commit(f: &Fixture) {
    let write = repo::Write::Delete {
        collection: repo::Nsid::new("group.opensocial.declaration").expect("declaration NSID"),
        rkey: "self".into(),
        swap: None,
    };
    let request = repo::ApplyWrites {
        world: Did::new(WORLD),
        writes: vec![write],
        swap_commit: None,
    };
    assert!(matches!(
        f.handle().run(request).await.expect("live shard"),
        Err(repo::RepoError::SceneWritesClosing)
    ));
}

/// A lost start reply cannot authorize a different operation or final head.
/// Publishing an earlier admission must change the pins before private play.
#[tokio::test]
async fn drain_preserves_the_public_head_and_private_scenes_never_advance_it() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let public = json!({"world":WORLD,"op":"open","title":"Public title","cast":[OWNER]});
    let (code, scene) = f.post(OPEN, public, OWNER).await;
    assert_eq!(code, StatusCode::OK, "{scene}");
    let scene_key = scene["scene"].as_str().unwrap();
    let row = f.get_scene(scene_key).await;
    let op = Tid::new().to_string();
    let admitted = f.admit(scene_key, OWNER, &op).await;
    assert_eq!(admitted.get("status"), Some(&json!("admitted")));
    let current = succeed(&f, &status()).await;
    let request = start(&current);
    let closing = succeed(&f, &request).await;
    assert_eq!(closing["phase"], "closing");
    rejects_public_commit(&f).await;
    let role = write("group.opensocial.role", "extra", &json!({"displayName":"Extra"}));
    assert!(matches!(
        f.handle().run(UpdateMembers(vec![role])).await.unwrap(),
        Err(spaces::SpaceError::Conflict)
    ));
    let stale = json!({"world":WORLD,"action":"finish","op":request["op"],"finalCid":closing["initial"]["cid"]});
    f.reopen().await;
    assert_eq!(succeed(&f, &status()).await, closing);
    assert_eq!(attempt(&f, &start(&current)).await.0, StatusCode::CONFLICT);
    assert_eq!(attempt(&f, &stale).await.0, StatusCode::CONFLICT);
    let private = json!({"world":WORLD,"op":"private","title":"Not public","cast":[OWNER]});
    for method in [OPEN, OPEN_MEMBERS] {
        assert!(!f.post(method, private.clone(), OWNER).await.0.is_success());
    }
    assert_eq!(publication::drain(f.handle()).await.unwrap().published, 1);
    let frozen = succeed(&f, &request).await;
    assert_eq!(frozen["phase"], "frozen");
    assert_eq!(attempt(&f, &stale).await.0, StatusCode::CONFLICT);
    let records = frozen["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.contains(&json!({"uri":format!("at://{WORLD}/{SCENE}/{scene_key}"),"cid":row["cid"]})));
    assert!(
        records
            .iter()
            .any(|pin| pin["uri"].as_str().unwrap().contains("/at.motet.pilot.admission/"))
    );
    assert!(!frozen.to_string().contains("Public title"));
    let world = Did::new(WORLD);
    let head = repo::head(f.handle().reader(), &world).await.unwrap().unwrap();
    assert_eq!(frozen["finalCid"], head.cid.to_string());
    assert_eq!(succeed(&f, &finish(&frozen)).await["phase"], "membersOnly");
    rejects_public_commit(&f).await;
    let (code, opened) = f.post(OPEN_MEMBERS, private, OWNER).await;
    assert_eq!(code, StatusCode::OK, "{opened}");
    assert_eq!(f.get_scene(scene_key).await, row);
    assert_eq!(repo::head(f.handle().reader(), &world).await.unwrap(), Some(head));
}

async fn untitled(f: &Fixture) -> String {
    let input = json!({"world":WORLD,"op":"untitled","title":"","cast":[OWNER]});
    let (code, response) = f.post(OPEN, input, OWNER).await;
    assert_eq!(code, StatusCode::OK, "{response}");
    response
        .get("scene")
        .and_then(Value::as_str)
        .expect("new public scene")
        .into()
}

/// The AppView cannot accept a legacy author post with a non-TID key.
/// Catches counting pending publications without checking their addresses.
#[tokio::test]
async fn an_unreadable_author_pin_stops_conversion_before_and_after_publication() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let scene = untitled(&f).await;
    let request = start(&succeed(&f, &status()).await);
    let admitted = f.admit(&scene, OWNER, "not-a-tid").await;
    assert_eq!(admitted.get("status"), Some(&json!("admitted")));
    assert_eq!(attempt(&f, &request).await.0, StatusCode::CONFLICT);
    let drained = publication::drain(f.handle()).await.expect("public worker drains");
    assert_eq!(drained.published, 1);
    for input in [&status(), &request] {
        assert_eq!(attempt(&f, input).await.0, StatusCode::CONFLICT);
    }
    f.reopen().await;
    let input = json!({"world":WORLD,"op":"after","title":"Still public"});
    assert_eq!(f.post(OPEN, input, OWNER).await.0, StatusCode::OK);
}

// A decision without an audience stays queued. It must not hold up the
// conversion of a different World on this shard.
async fn queue_elsewhere(f: &Fixture) {
    let world = Did::new("did:web:elsewhere.test");
    let scene = SceneId::new("elsewhere");
    let author = Did::new(OWNER);
    let post = StrongRef::new(
        RecordUri::new(format!("at://{OWNER}/at.motet.pilot.post/elsewhere")),
        Cid::new(atproto_dasl::cid::compute_cid(b"elsewhere").to_string()),
    );
    for entry in [
        Entry::Begin {
            world: world.clone(),
            epoch: 1,
        },
        Entry::Apply {
            world: world.clone(),
            op: OperationId::new("open"),
            command: Command::OpenScene {
                scene: scene.clone(),
                cast: [author.clone()].into(),
            },
        },
        Entry::Apply {
            world,
            op: OperationId::new("admit"),
            command: Command::Admit {
                post: ReadBack { post, author, scene },
                replaces: None,
            },
        },
    ] {
        f.handle()
            .submit(entry)
            .await
            .expect("World writer")
            .expect("valid command");
    }
}

/// A closing queued behind its admission is still part of the frozen set.
/// A later, stalled publication for another World must not block it.
#[tokio::test]
async fn an_untitled_scene_includes_its_last_closing_before_conversion() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let scene = untitled(&f).await;
    let key = Tid::new().to_string();
    let admitted = f.admit(&scene, OWNER, &key).await;
    assert_eq!(admitted.get("status"), Some(&json!("admitted")));
    let post = RecordUri::new(format!("at://{OWNER}/at.motet.pilot.post/{key}"));
    let deletion = cutoff::raw(f.handle(), "delete", Command::ObserveDeletion { post }).await;
    assert!(matches!(deletion, Ok(Outcome::Closed(_))));
    let request = start(&succeed(&f, &status()).await);
    let closing = succeed(&f, &request).await;
    assert_eq!(closing.get("phase"), Some(&json!("closing")));
    queue_elsewhere(&f).await;
    let first = publication::Publish {
        key: motet_tenor::store::keys::publication_queue(0).into(),
    };
    assert!(
        f.handle()
            .run(first)
            .await
            .expect("World writer")
            .expect("admission publishes")
    );
    f.reopen().await;
    assert_eq!(succeed(&f, &status()).await, closing);
    let drained = publication::drain(f.handle()).await.expect("remaining queue");
    assert_eq!((drained.published, drained.failed), (1, 1));
    let frozen = succeed(&f, &request).await;
    let pins = frozen.get("records").and_then(Value::as_array).expect("frozen pins");
    assert_eq!(pins.len(), 3);
    for collection in [SCENE, "at.motet.pilot.admission", "at.motet.pilot.closing"] {
        let prefix = format!("at://{WORLD}/{collection}/");
        assert!(pins.iter().any(|pin| {
            pin.get("uri")
                .and_then(Value::as_str)
                .is_some_and(|uri| uri.starts_with(&prefix))
        }));
    }
    let done = succeed(&f, &finish(&frozen)).await;
    assert_eq!(done.get("phase"), Some(&json!("membersOnly")));
}

/// The private roster starts at conversion, not the first public join. A
/// listRepoOps sync must not reveal former members, even with no values.
#[tokio::test]
async fn current_member_can_sync_a_roster_snapshot_but_not_its_former_players() {
    let mut f = Fixture::public().await;
    prepare(&mut f).await;
    let (code, offer) = f.post(MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    assert_eq!(code, StatusCode::OK, "{offer}");
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    let (code, joined) = f.post(MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(code, StatusCode::OK, "{joined}");
    roster_consent::accept(&f, STRANGER).await;
    let request = start(&succeed(&f, &status()).await);
    let frozen = succeed(&f, &request).await;
    succeed(&f, &finish(&frozen)).await;
    let world = Did::new(WORLD);
    let space = spaces::world_space(&world, spaces::MEMBERS).unwrap();
    let holder = generate_key(KeyType::P256Private).unwrap();
    let delegation = create_delegation_token(STRANGER, &space, &f.signing, DELEGATION_TOKEN_TTL_SECS).unwrap();
    let mut body = json!({"space":space.to_string(),"credentialKey":to_public(&holder).unwrap().to_string()});
    let mint = |request: &Value| {
        let req = Request::post("/xrpc/com.atproto.space.authorizeSpaceSync")
            .header("content-type", "application/json")
            .body(Body::from(request.to_string()))
            .unwrap();
        f.router().oneshot(req)
    };
    assert!(!mint(&body).await.unwrap().status().is_success());
    body["delegationToken"] = delegation.into();
    let (code, minted) = response(mint(&body).await.unwrap()).await;
    assert_eq!(code, StatusCode::OK);
    let kem = f.handle().reader().key(&world, Purpose::Kem).await.unwrap().unwrap();
    let encapsulation = encapsulate(&to_public(&kem).unwrap()).unwrap();
    let read = |method: &str, extra: &str| {
        let signature = sign_credential_use(minted["credential"].as_str().unwrap(), WORLD, &holder).unwrap();
        let mut req = Request::get(format!(
            "/xrpc/com.atproto.space.{method}?space={space}&repo={WORLD}{extra}"
        ));
        for (name, value) in signature.iter() {
            req = req.header(axum::http::HeaderName::from_static(name), value);
        }
        let req = req
            .header(
                ACCEPT_SIGNATURE_HEADER,
                format_mac_request(MacProfile::Commit, &encapsulation.key_share).unwrap(),
            )
            .body(Body::empty())
            .unwrap();
        f.router().oneshot(req)
    };
    let snapshot = read("getRepo", "").await.unwrap();
    assert_eq!(snapshot.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(snapshot.into_body(), 1024 * 1024).await.unwrap();
    assert!(bytes.windows(STRANGER.len()).any(|row| row == STRANGER.as_bytes()));
    assert!(!bytes.windows(PLAYER.len()).any(|row| row == PLAYER.as_bytes()));
    let (_, current) = response(read("getLatestCommit", "").await.unwrap()).await;
    let rev = current["commit"]["rev"].as_str().unwrap();
    for query in [String::new(), format!("&cursor={rev}/0&excludeValues=true")] {
        let (code, old) = response(read("listRepoOps", &query).await.unwrap()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert_eq!(old["error"], "InvalidCursor");
    }
    let (code, delta) = response(read("listRepoOps", &format!("&since={rev}")).await.unwrap()).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(delta["ops"], json!([]));
    let (_, roster) = f.post(MEMBERSHIP, memberships::private(status()), OWNER).await;
    let revision = &roster["members"][0]["revision"];
    assert_ne!(*revision, joined["revision"]);
    assert_eq!(
        f.post(
            MEMBERSHIP,
            memberships::private(memberships::respond(revision, "leave")),
            STRANGER
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(!read("getRepo", "").await.unwrap().status().is_success());
}
