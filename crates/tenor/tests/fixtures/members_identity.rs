use atproto_record::tid::Tid;
use bytes::Bytes;
use motet_lexicons::at_motet_pilot_play_openmembersscene::OpenMembersSceneOutput;
use motet_lexicons::at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE;
use motet_lexicons::at_motet_pilot_tenor_createmembersworld::CreateMembersWorldOutput;
use motet_tenor::scenes::OPEN_MEMBERS;
use motet_tenor::shard::{Entry, Mutation, Write};
use motet_tenor::{repo, spaces, world};

use super::*;

const RESERVE: &str = api::RESERVE_MEMBERS_WORLD.nsid;
const FINISH: &str = api::CREATE_MEMBERS_WORLD.nsid;
const PUBLIC_OPEN: &str = "at.motet.pilot.play.openScene";
const READ: &str = "at.motet.pilot.tenor.checkReaderAccess";
const SCENE: &str = "at.motet.pilot.scene";

#[path = "members_receipt.rs"]
mod members_receipt;

fn reservation(f: &Fixture, op: &str, handle: &str, public_meta: bool) -> Value {
    json!({"op": op, "handle": handle, "rotationKey": to_public(&f.rotation).expect("public rotation key").to_string(),
        "tenorRotationKey": false, "visibility": if public_meta {"public"} else {"private"}})
}

async fn account_call(f: &Fixture, method: &str, request: Value) -> (StatusCode, Value) {
    f.post(method, request, OWNER, f.hosting.service_did()).await
}

async fn reserve(f: &Fixture, request: Value) -> (ReserveWorldOutput, Value) {
    let (status, reply) = account_call(f, RESERVE, request).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let reserved = serde_json::from_value(reply.clone()).expect("reserve contract");
    (reserved, reply)
}

fn signed_request(f: &Fixture, reserved: &ReserveWorldOutput) -> (Did, Value) {
    let operation = Fixture::signed(reserved, &f.rotation);
    let did = atproto_identity::plc::Did::from_genesis(&operation)
        .expect("signed DID")
        .to_string();
    (
        Did::new(did),
        json!({"reservation": reserved.reservation, "signedOperation": operation}),
    )
}

async fn reader(f: &Fixture, world: &Did, space: &str, who: &str) -> (StatusCode, Value) {
    let params = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("space", space)
        .finish();
    let request = Request::get(format!("/xrpc/{READ}?{params}"))
        .header(
            "authorization",
            format!("Bearer {}", f.token(who, &format!("{world}#motet_tenor"), READ)),
        )
        .body(Body::empty())
        .expect("read-access request");
    let response = f.router().oneshot(request).await.expect("read response");
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .expect("reader response is private"),
        "private, no-store"
    );
    response_json(response).await
}

/// The same owner-signed intent survives PLC ambiguity and replay without ever placing a scene in public sync.
#[tokio::test]
async fn members_birth_reconciles_then_owner_opens_exactly_one_private_scene() {
    let mut f = Fixture::with_members_world_writes(true).await;
    // Metadata remains independent: choose a public profile but private scenes.
    let draft = reservation(&f, "fresh-members", "members.motet.test", true);
    let (reserved, reservation_reply) = reserve(&f, draft.clone()).await;
    assert_eq!(
        account_call(&f, RESERVE, draft.clone()).await,
        (StatusCode::OK, reservation_reply)
    );
    assert_eq!(
        account_call(&f, api::RESERVE_WORLD.nsid, draft).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.plc.submission_count(), 0);
    let (did, request) = signed_request(&f, &reserved);
    assert!(
        world::get(f.shard.reader(), &did)
            .await
            .expect("World lookup")
            .is_none()
    );
    assert_eq!(
        account_call(&f, api::CREATE_WORLD.nsid, request.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.post(FINISH, request.clone(), OTHER, f.hosting.service_did()).await.0,
        StatusCode::FORBIDDEN
    );
    let wrong = f.token(OWNER, f.hosting.service_did(), api::CREATE_WORLD.nsid);
    assert_eq!(
        f.post_token(FINISH, request.clone(), &wrong).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.plc.submission_count(), 0);

    f.plc.script(Fault::refuse(503, "Unavailable"));
    assert_eq!(
        account_call(&f, FINISH, request.clone()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert!(
        world::get(f.shard.reader(), &did)
            .await
            .expect("World lookup after failure")
            .is_none()
    );
    f.reopen().await;
    assert_eq!(
        account_call(&f, api::CREATE_WORLD.nsid, request.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, created) = account_call(&f, FINISH, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let receipt: CreateMembersWorldOutput = serde_json::from_value(created.clone()).expect("typed create contract");
    assert_eq!(receipt.did, did.as_str());
    assert_eq!(created.get("sceneRead"), Some(&json!("membersOnly")));
    let private = f.plc.submissions_for(did.as_str());
    assert_eq!(private.len(), 2);
    let rotation = to_public(&f.rotation).expect("browser public rotation key").to_string();
    assert!(
        private
            .iter()
            .all(|body| body.operation.get("rotationKeys") == Some(&json!([rotation])))
    );
    assert!(
        f.shard
            .reader()
            .key(&did, Purpose::Rotation)
            .await
            .expect("rotation lookup")
            .is_none()
    );
    f.reopen().await;
    assert_eq!(
        account_call(&f, FINISH, request.clone()).await,
        (StatusCode::OK, created)
    );
    assert_eq!(
        account_call(&f, api::CREATE_WORLD.nsid, request).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(f.plc.submission_count(), 2);

    check_first_private_scene(&f, &did).await;
}

async fn check_first_private_scene(f: &Fixture, did: &Did) {
    let members = spaces::world_space(did, spaces::MEMBERS).expect("canonical roster");
    let signature = spaces::record(f.shard.reader(), &members, "group.opensocial.membership", OWNER)
        .await
        .expect("signed roster lookup")
        .expect("owner membership");
    let signed = atproto_dasl::from_slice_to_json(&signature.value).expect("owner membership record");
    assert_eq!(
        signed.get("roles"),
        Some(&json!([spaces::OWNER_ROLE, spaces::WORLD_MEMBER_ROLE]))
    );
    assert_eq!(reader(f, did, &members.to_string(), OWNER).await.0, StatusCode::OK);
    assert_eq!(
        reader(f, did, &members.to_string(), OTHER).await.0,
        StatusCode::NOT_FOUND
    );
    let declaration =
        format!("/xrpc/com.atproto.repo.getRecord?repo={did}&collection=group.opensocial.declaration&rkey=self");
    assert_eq!(query(f.router(), &declaration).await.0, StatusCode::OK);

    let head = repo::head(f.shard.reader(), did).await.expect("public head");
    let before = f
        .shard
        .reader()
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("firehose history");
    let open = json!({"op":"members-scene", "world": did.as_str(), "title":"Unique members scene prose"});
    assert_eq!(
        f.post(PUBLIC_OPEN, open.clone(), OWNER, did.as_str()).await.0,
        StatusCode::FORBIDDEN
    );
    let wrong = f.token(OWNER, did.as_str(), PUBLIC_OPEN);
    assert_eq!(
        f.post_token(OPEN_MEMBERS, open.clone(), &wrong).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.post(OPEN_MEMBERS, open.clone(), OTHER, did.as_str()).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = f.post(OPEN_MEMBERS, open.clone(), OWNER, did.as_str()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let opened: OpenMembersSceneOutput = serde_json::from_value(body.clone()).expect("typed private open result");
    Tid::decode(&opened.generation).expect("writer generation");
    Tid::decode(&opened.scene).expect("writer scene key");
    assert_eq!(
        opened.space,
        format!("at:space/{did}/{}/{}", MEMBERS_SCENE, opened.scene)
    );
    assert_eq!(opened.uri, format!("{}/{did}/{SCENE}/{}", opened.space, opened.scene));
    assert_eq!(
        reader(f, did, &opened.space, OWNER).await.1.get("generation"),
        Some(&json!(opened.generation))
    );
    assert_eq!(reader(f, did, &opened.space, OTHER).await.0, StatusCode::NOT_FOUND);
    let (_, retry) = f.post(OPEN_MEMBERS, open, OWNER, did.as_str()).await;
    assert_eq!(retry, body);
    assert_eq!(
        f.shard
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("firehose history"),
        before
    );
    assert_eq!(repo::head(f.shard.reader(), did).await.expect("public head"), head);
    let lookup = format!(
        "/xrpc/com.atproto.repo.getRecord?repo={did}&collection={SCENE}&rkey={}",
        opened.scene
    );
    let (_, missing) = query(f.router(), &lookup).await;
    assert_eq!(missing.get("error"), Some(&json!("RecordNotFound")));
}

/// Only the opener’s explicit label belongs in the members index. Neither a
/// receipt replay with a changed label nor a generic Space write can opt in
/// an unlabeled scene, rename it, or copy its private title into the index.
#[tokio::test]
async fn only_an_explicit_label_at_open_reaches_the_members_index() {
    let mut f = Fixture::with_members_world_writes(true).await;
    let (reserved, _) = reserve(&f, reservation(&f, "directory", "directory.motet.test", false)).await;
    let (did, request) = signed_request(&f, &reserved);
    assert_eq!(account_call(&f, FINISH, request).await.0, StatusCode::OK);
    let members = spaces::world_space(&did, spaces::MEMBERS).unwrap();
    let title = "Secret meeting at dawn";
    let open = |op| json!({"op": op, "world": did.as_str(), "title": title});
    let mut labeled = open("listed");
    for invalid in [json!(""), json!(" "), json!("a\tb"), json!("x".repeat(81))] {
        labeled["directoryLabel"] = invalid;
        assert_eq!(
            f.post(OPEN_MEMBERS, labeled.clone(), OWNER, did.as_str()).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let name = "The Raven";
    labeled["directoryLabel"] = name.into();
    for (mut request, expected) in [(open("unlisted"), None), (labeled, Some(name))] {
        let (status, reply) = f.post(OPEN_MEMBERS, request.clone(), OWNER, did.as_str()).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let opened: OpenMembersSceneOutput = serde_json::from_value(reply.clone()).unwrap();
        f.reopen().await;
        assert_eq!(
            f.post(OPEN_MEMBERS, request.clone(), OWNER, did.as_str()).await,
            (status, reply)
        );
        request["directoryLabel"] = "Changed".into();
        assert_eq!(
            f.post(OPEN_MEMBERS, request, OWNER, did.as_str()).await.0,
            StatusCode::BAD_REQUEST
        );

        let collection = "group.opensocial.space";
        let row = spaces::record(f.shard.reader(), &members, collection, &opened.generation)
            .await
            .unwrap()
            .expect("World index entry");
        let mut record = atproto_dasl::from_slice_to_json(&row.value).unwrap();
        assert_eq!(record["space"], opened.space);
        assert_eq!(record.get("motetDirectoryLabel"), expected.map(Value::from).as_ref());
        assert!(!record.to_string().contains(title));
        record["motetDirectoryLabel"] = title.into();
        let overwrite = json!({"space":members.to_string(), "repo":did.as_str(), "collection": collection,
            "rkey":opened.generation, "record":record });
        assert_eq!(
            f.post("com.atproto.space.putRecord", overwrite, OWNER, did.as_str())
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
    }
}

/// Default deployments do not register the experimental operations, even for signed callers.
#[tokio::test]
async fn private_routes_require_operator_opt_in() {
    let f = Fixture::new().await;
    let draft = reservation(&f, "pilot-off", "not-started.motet.test", false);
    assert_eq!(account_call(&f, RESERVE, draft).await.0, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(account_call(&f, FINISH, json!({})).await.0, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        f.post(OPEN_MEMBERS, json!({}), OWNER, OWNER).await.0,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(f.plc.submission_count(), 0);
}

async fn write(f: &Fixture, key: Vec<u8>, value: impl Into<Bytes>) {
    f.shard
        .submit(Entry::Write(Write {
            mutations: vec![Mutation {
                key: key.into(),
                value: Some(value.into()),
            }],
            events: Vec::new(),
        }))
        .await
        .expect("durable test fixture")
        .expect("test fixture applied");
}

/// Cross-method, stale or inconsistent intents cannot publish or repurpose an existing World.
#[tokio::test]
async fn private_reservation_never_falls_back_or_takes_an_existing_identity() {
    let f = Fixture::with_members_world_writes(true).await;
    let mut draft = reservation(&f, "reserved", "collision.motet.test", false);
    draft
        .as_object_mut()
        .expect("draft")
        .insert("tenorRotationKey".into(), true.into());
    assert_eq!(account_call(&f, RESERVE, draft).await.0, StatusCode::BAD_REQUEST);
    let public = f.reserve("legacy.motet.test", false).await;
    let (public_did, public_request) = signed_request(&f, &public);
    assert_eq!(
        account_call(&f, FINISH, public_request.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(f.plc.submission_count(), 0);
    let (status, legacy_receipt) = account_call(&f, api::CREATE_WORLD.nsid, public_request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{legacy_receipt}");
    assert!(legacy_receipt.get("sceneRead").is_none());
    assert_eq!(account_call(&f, FINISH, public_request).await.0, StatusCode::NOT_FOUND);
    let signal = json!({"op":"irrelevant", "world":public_did.as_str(), "title":"must not open"});
    assert!(
        !f.post(OPEN_MEMBERS, signal, OWNER, public_did.as_str())
            .await
            .0
            .is_success()
    );
    assert!(
        f.shard
            .reader()
            .get(&keys::members_only_scenes(&public_did))
            .await
            .expect("policy lookup")
            .is_none()
    );

    let (private, _) = reserve(&f, reservation(&f, "reserve-colliding", "collision.motet.test", false)).await;
    let (candidate, private_request) = signed_request(&f, &private);
    assert_eq!(
        account_call(
            &f,
            api::RESERVE_WORLD.nsid,
            reservation(&f, "other-op", "collision.motet.test", false)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let forged = json!({"reservation": private.reservation, "signedOperation": Fixture::signed(&private, &f.signing)});
    assert_eq!(account_call(&f, FINISH, forged).await.0, StatusCode::BAD_REQUEST);
    let conflict_key = keys::sealed_key(&candidate, Purpose::Signing);
    write(&f, conflict_key.clone(), Bytes::from_static(b"unrelated stored key")).await;
    assert_eq!(
        account_call(&f, FINISH, private_request).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        f.shard.reader().get(&conflict_key).await.expect("key lookup"),
        Some(Bytes::from_static(b"unrelated stored key"))
    );
    assert!(
        world::get(f.shard.reader(), &candidate)
            .await
            .expect("candidate lookup")
            .is_none()
    );
    assert_eq!(f.plc.submission_count(), 1);
}

/// The writer preserves an unknown reservation without letting it poison unrelated draft expiry.
#[tokio::test]
async fn unknown_private_reservation_never_publishes_or_blocks_other_expiry() {
    let f = Fixture::with_members_world_writes(true).await;
    let (private, _) = reserve(&f, reservation(&f, "unknown-draft", "unknown.motet.test", false)).await;
    let (_, private_request) = signed_request(&f, &private);
    write(
        &f,
        keys::reservation(&private.reservation),
        Bytes::from_static(b"members-v99:{}"),
    )
    .await;
    for method in [FINISH, api::CREATE_WORLD.nsid] {
        assert_eq!(
            account_call(&f, method, private_request.clone()).await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
    let public = f.reserve("sweep-public.motet.test", false).await;
    write(
        &f,
        keys::reservation_expiry(&public.reservation, 1),
        public.reservation.clone(),
    )
    .await;
    let now = SystemTime::now() + Duration::from_hours(25);
    let sweep = f
        .shard
        .run(SweepReservations { now, limit: 1 })
        .await
        .expect("expiry writer")
        .expect("first page");
    assert_eq!(sweep.removed, 0);
    assert_eq!(sweep.quarantined_inconsistent, 1);
    assert_eq!(sweep.quarantined_unreadable, 1);
    assert!(sweep.another_page, "bad entries must not delay the next page");

    let (new_private, _) = reserve(&f, reservation(&f, "second-draft", "sweep-members.motet.test", false)).await;
    let sweep = f
        .shard
        .run(SweepReservations { now, limit: 1 })
        .await
        .expect("expiry writer")
        .expect("next page");
    assert_eq!(sweep.removed, 2, "one bounded window for each index");
    assert_eq!(sweep.quarantined_inconsistent, 0);
    assert_eq!(sweep.quarantined_unreadable, 0);
    for id in [public.reservation, new_private.reservation] {
        assert!(
            f.shard
                .reader()
                .get(&keys::reservation(&id))
                .await
                .expect("expiry lookup")
                .is_none()
        );
    }
    let sweep = f
        .shard
        .run(SweepReservations { now, limit: 1 })
        .await
        .expect("expiry writer")
        .expect("empty page");
    assert!(!sweep.another_page);
    assert!(
        f.shard
            .reader()
            .get(&keys::reserved_key(&private.reservation, Purpose::Signing))
            .await
            .expect("unknown draft keys are preserved")
            .is_some()
    );
    assert_eq!(
        f.shard
            .reader()
            .get(&keys::reservation(&private.reservation))
            .await
            .expect("unknown state preserved"),
        Some(Bytes::from_static(b"members-v99:{}"))
    );
    assert_eq!(f.plc.submission_count(), 0);
}
