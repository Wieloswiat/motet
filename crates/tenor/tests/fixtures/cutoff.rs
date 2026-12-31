use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode};
use motet_net::identity::DidResolver;
use motet_rules::world::{Command, Outcome};
use motet_rules::{Cid, Did, OperationId, RecordUri, SceneId, StrongRef};
use motet_tenor::admission::{self, Decision, FetchError, Fetched, Records, Request};
use motet_tenor::publication::{self, Destination};
use motet_tenor::repo;
use motet_tenor::shard::{Entry, Handle, Op, Rejected, Txn};
use motet_tenor::spaces::{self, SpaceError};
use motet_tenor::store::keys;
use motet_tenor::world::{self, START_CLOSING, StartClosing, StartedClosing};
use motet_xrpc::Caller;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower::ServiceExt as _;

use super::{ADMIT, CLOSE, Fixture, GM, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SCENE, SET_CAST, WORLD, response};

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs()
}

async fn signed(f: &Fixture, issuer: &str, audience: &str, method: &str, at: u64) -> Caller {
    let resolver = DidResolver::new(f.fetcher.clone(), f.plc.origin());
    let jwt = f.token_at(issuer, audience, method, at);
    motet_xrpc::service_auth::verify(&jwt, &resolver, |aud| aud == audience, method, at)
        .await
        .expect("valid PDS service signature")
}

async fn start(f: &Fixture, caller: Caller, op: &str, revision: u64) -> Result<StartedClosing, SpaceError> {
    let op = StartClosing::new(caller, Did::new(WORLD), op.into(), revision)?;
    f.handle().run(op).await.expect("start reaches the writer")
}

pub(super) async fn owner_start(f: &Fixture, op: &str) -> StartedClosing {
    let caller = signed(f, OWNER, WORLD, START_CLOSING, now()).await;
    start(f, caller, op, 0).await.expect("owner starts Closing")
}

async fn open(f: &Fixture) -> (Value, Value) {
    let input = json!({"op":"before-cutoff","world":WORLD,"title":"Public before cutoff","cast":[PLAYER]});
    let (status, record) = f.post(OPEN, input.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{record}");
    (input, record)
}

fn admission(op: &str) -> Value {
    json!({"world": WORLD, "op": op,
        "post": {"uri": format!("at://{PLAYER}/at.motet.pilot.post/{op}"),
            "cid": atproto_dasl::cid::compute_cid(op.as_bytes()).to_string()}})
}

fn author_request(op: &str, body: &Value) -> Request {
    Request {
        op: OperationId::new(op),
        world: Did::new(WORLD),
        post: StrongRef::new(
            RecordUri::new(body.pointer("/post/uri").and_then(Value::as_str).expect("post uri")),
            Cid::new(body.pointer("/post/cid").and_then(Value::as_str).expect("post CID")),
        ),
        replaces: None,
    }
}

pub(super) async fn raw(handle: &Handle, name: &str, command: Command) -> motet_tenor::shard::Applied {
    handle
        .submit(Entry::Apply {
            world: Did::new(WORLD),
            op: OperationId::new(name),
            command,
        })
        .await
        .expect("rules request reaches the writer")
}

async fn owner_role(f: &Fixture, issuer: &str, member: &str, roles: &[&str]) {
    let world = Did::new(WORLD);
    let roster = spaces::world_space(&world, spaces::MEMBERS).expect("members Space");
    let request = json!({"repo":WORLD,"space":roster.to_string(),"collection":"group.opensocial.membership",
        "rkey":member,"record":super::membership(member, roles)});
    let (status, reply) = f.post("com.atproto.space.putRecord", request, issuer).await;
    assert_eq!(status, StatusCode::OK, "{issuer} changing {member}: {reply}");
}

async fn grant_nonowner_repo_scope(f: &Fixture) {
    let roster = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("member Space");
    let row = spaces::record(f.handle().reader(), &roster, "group.opensocial.permissions", "self")
        .await
        .expect("permissions lookup")
        .expect("permissions exist");
    let mut permissions = atproto_dasl::from_slice_to_json(&row.value).expect("permissions DRISL");
    let grants = permissions
        .get_mut("grants")
        .and_then(Value::as_array_mut)
        .expect("grants exist");
    let gm = grants
        .iter_mut()
        .find(|grant| grant["role"] == spaces::GM_ROLE)
        .expect("GM grant exists");
    gm["scopes"].as_array_mut().expect("scopes exist").push("repo:*".into());
    let mut update = super::write("group.opensocial.permissions", "self", &permissions);
    update.action = atproto_space::space_repo::OpAction::Update;
    f.admin(vec![update]).await;
}

/// The exact current owner may freeze once; a stale token cannot recover the receipt.
/// Catches relying on the creator DID, cached role, repo scope, or session alone.
#[tokio::test]
async fn cutoff_checks_the_current_signed_owner_and_exact_receipt() {
    let mut f = Fixture::new().await;
    grant_nonowner_repo_scope(&f).await;
    for (actor, world, method, when) in [
        (GM, WORLD, START_CLOSING, now()),
        (OWNER, MEMBER, START_CLOSING, now()),
        (OWNER, WORLD, OPEN, now()),
        (OWNER, WORLD, START_CLOSING, now() - 120),
    ] {
        assert!(matches!(
            start(&f, signed(&f, actor, world, method, when).await, "freeze", 0).await,
            Err(SpaceError::NotAuthorized)
        ));
    }
    let no_route = HttpRequest::post(format!("/xrpc/{START_CLOSING}"))
        .header(
            "authorization",
            format!("Bearer {}", f.token(OWNER, WORLD, START_CLOSING)),
        )
        .header("content-type", "application/json")
        .body(Body::from(r#"{"op":"freeze","expectedRevision":0}"#))
        .expect("cutoff request");
    let reply = f.router().oneshot(no_route).await.expect("registry response");
    assert_eq!(reply.status(), StatusCode::NOT_IMPLEMENTED);
    owner_role(&f, OWNER, MEMBER, &[spaces::OWNER_ROLE, "member"]).await;
    let founder = signed(&f, OWNER, WORLD, START_CLOSING, now()).await;
    assert!(matches!(
        start(&f, founder.clone(), "freeze", 1).await,
        Err(SpaceError::Conflict)
    ));
    owner_role(&f, MEMBER, OWNER, &[]).await;
    assert!(matches!(
        start(&f, founder, "freeze", 0).await,
        Err(SpaceError::NotAuthorized)
    ));
    let second = signed(&f, MEMBER, WORLD, START_CLOSING, now()).await;
    let receipt = start(&f, second.clone(), "freeze", 0)
        .await
        .expect("current owner starts conversion");
    assert_eq!(receipt.revision, 1);
    f.reopen().await;
    assert!(matches!(
        start(&f, second, "freeze", 0).await,
        Err(SpaceError::NotAuthorized)
    ));
    for (op, revision) in [("freeze", 1), ("other-op", 0)] {
        let caller = signed(&f, MEMBER, WORLD, START_CLOSING, now()).await;
        assert!(matches!(
            start(&f, caller, op, revision).await,
            Err(SpaceError::Conflict)
        ));
    }
    let caller = signed(&f, MEMBER, WORLD, START_CLOSING, now()).await;
    assert_eq!(
        start(&f, caller, "freeze", 0)
            .await
            .expect("exact historical cutoff receipt"),
        receipt
    );
    let audits = f.audit().await;
    let mut cutoffs = audits.iter().filter(|row| row["action"] == START_CLOSING);
    let audit = cutoffs.next().expect("cutoff has a signed audit");
    assert_eq!(audit["subject"], format!("at://{WORLD}"));
    assert_eq!(audit["actor"], MEMBER);
    assert!(cutoffs.next().is_none());
}

/// A failed cutoff audit leaves the legacy writer open, and fresh members-only Worlds remain writable privately.
#[tokio::test]
async fn closing_does_not_replace_a_fresh_members_world_or_survive_a_failed_audit() {
    let f = Fixture::new().await;
    let world = Did::new(WORLD);
    f.handle()
        .run(super::MarkAuditSpaceDeleted(world.clone()))
        .await
        .expect("writer response")
        .expect("audit tombstone");
    let owner = signed(&f, OWNER, WORLD, START_CLOSING, now()).await;
    let error = start(&f, owner, "freeze", 0)
        .await
        .expect_err("missing audit prevents cutoff");
    assert!(matches!(error, SpaceError::Deleted));
    assert!(
        f.handle()
            .reader()
            .get(&keys::members_only_scenes(&world))
            .await
            .expect("policy lookup")
            .is_none()
    );
    let private = Fixture::with_scene_policy(true).await;
    let owner = signed(&private, OWNER, WORLD, START_CLOSING, now()).await;
    assert!(matches!(
        start(&private, owner, "freeze", 0).await,
        Err(SpaceError::Conflict)
    ));
    private
        .open_members(super::private_input("new"), &private.token(GM, WORLD, OPEN_MEMBERS))
        .await
        .expect("fresh members scene opens");
}

/// Freeze scene/rules writes across restart, leaving the public history intact and exact receipts retryable.
#[tokio::test]
async fn closing_freezes_public_scene_and_admission_writes_without_activating_private_mode() {
    let mut f = Fixture::new().await;
    let world = Did::new(WORLD);
    let (input, scene) = open(&f).await;
    let key = scene["scene"].as_str().expect("scene result contains key");
    let admitted = f.admit(key, PLAYER, "committed").await;
    let identity = world::get(f.handle().reader(), &world)
        .await
        .expect("World reads")
        .expect("World exists");
    let cutoff = owner_start(&f, "freeze").await;
    f.reopen().await;
    let (status, retry) = f.post(OPEN, input, GM).await;
    assert_eq!(status, StatusCode::OK, "{retry}");
    assert_eq!(retry, scene);
    assert_eq!(
        f.post(ADMIT, admission("committed"), PLAYER).await,
        (StatusCode::OK, admitted)
    );
    assert_eq!(f.post(ADMIT, admission("new"), PLAYER).await.0, StatusCode::FORBIDDEN);
    reject_new_scene_writes(&f, key, &scene).await;
    assert!(
        f.open_members(super::private_input("private"), &f.token(GM, WORLD, OPEN_MEMBERS))
            .await
            .is_err()
    );
    let close = Command::CloseScene {
        scene: SceneId::new(key),
    };
    assert_eq!(
        raw(f.handle(), "raw-close", close).await,
        Err(Rejected::SceneWritesClosing(world.clone()))
    );
    let reader = f.handle().reader();
    assert_eq!(
        world::get(reader, &world)
            .await
            .expect("World reads")
            .expect("World exists")
            .epoch,
        identity.epoch
    );
    assert_eq!(f.get_scene(key).await["value"]["title"], "Public before cutoff");
    assert_eq!(
        repo::head(reader, &world).await.expect("public head reads"),
        Some(cutoff.initial_public_head)
    );
}

async fn reject_new_scene_writes(f: &Fixture, key: &str, scene: &Value) {
    let row = f.get_scene(key).await;
    for (method, body) in [
        (OPEN, json!({"op":"after","world":WORLD,"title":"no publish"})),
        (
            SET_CAST,
            json!({"op":"new-cast","world":WORLD,"scene":key,"cast":[],"swapRecord":scene["cid"]}),
        ),
        (
            CLOSE,
            json!({"op":"new-close","world":WORLD,"scene":key,"swapRecord":scene["cid"]}),
        ),
        (
            "com.atproto.repo.putRecord",
            json!({"repo":WORLD,"rkey":key,"collection":SCENE,"record":row.get("value").expect("scene record")}),
        ),
    ] {
        assert!(!f.post(method, body, OWNER).await.0.is_success(), "{method}");
    }
    let apply = repo::ApplyWrites {
        world: Did::new(WORLD),
        writes: vec![repo::Write::Delete {
            collection: repo::Nsid::new(SCENE).expect("scene NSID"),
            rkey: key.into(),
            swap: None,
        }],
        swap_commit: None,
    };
    assert!(matches!(
        f.handle().run(apply).await.expect("raw repo writer response"),
        Err(repo::RepoError::SceneWritesClosing)
    ));
}

/// The cutoff permits exactly the already-decided admission and deletion to drain to their original public repo.
#[tokio::test]
async fn queued_public_admission_and_closing_drain_once_but_new_deletion_is_not_accepted() {
    let mut f = Fixture::new().await;
    let world = Did::new(WORLD);
    let (_, scene) = open(&f).await;
    let key = scene["scene"].as_str().expect("scene result contains key");
    key.clone_into(&mut f.repos.scene.lock().expect("fixture scene mutex"));
    let existing = author_request("automatic-before", &admission("automatic-before"));
    let decision = admission::admit(f.handle(), &f.repos, existing.clone())
        .await
        .expect("automatic admission");
    assert!(matches!(decision, Decision::Decided(Ok(Outcome::Admitted(_)))));
    let deletion = Command::ObserveDeletion {
        post: existing.post.uri.clone(),
    };
    let deleted = raw(f.handle(), "previous-delete", deletion.clone()).await;
    assert!(matches!(deleted, Ok(Outcome::Closed(_))));
    let still_admitted = author_request("another-admission", &admission("another-admission"));
    assert!(matches!(
        admission::admit(f.handle(), &f.repos, still_admitted.clone()).await,
        Ok(Decision::Decided(Ok(Outcome::Admitted(_))))
    ));
    let old_feed = f
        .handle()
        .reader()
        .scan(keys::EVENTS, None, 10)
        .await
        .expect("public feed reads");
    let cutoff = owner_start(&f, "freeze").await;
    assert_eq!(cutoff.publication_before, 3);
    f.reopen().await;
    assert_eq!(
        admission::admit(f.handle(), &NeverRead, existing)
            .await
            .expect("historical automatic receipt"),
        decision
    );
    assert_eq!(raw(f.handle(), "previous-delete", deletion.clone()).await, deleted);
    assert_eq!(
        raw(
            f.handle(),
            "later-delete",
            Command::ObserveDeletion {
                post: still_admitted.post.uri
            }
        )
        .await,
        Err(Rejected::SceneWritesClosing(world.clone()))
    );
    let reader = f.handle().reader();
    assert_eq!(
        repo::head(reader, &world).await.expect("public head reads"),
        Some(cutoff.initial_public_head.clone())
    );
    assert_eq!(
        reader.scan(keys::EVENTS, None, 10).await.expect("public feed reads"),
        old_feed
    );
    let drained = publication::drain(f.handle())
        .await
        .expect("historical publication drain");
    assert_eq!((drained.published, drained.failed), (3, 0));
    let feed = reader.scan(keys::EVENTS, None, 10).await.expect("public feed reads");
    assert!(feed.starts_with(&old_feed));
    assert_eq!(feed.len(), old_feed.len() + 3);
    for (index, collection) in [
        (0, "at.motet.pilot.admission"),
        (1, "at.motet.pilot.closing"),
        (2, "at.motet.pilot.admission"),
    ] {
        let bytes = reader
            .get(&keys::publication(index))
            .await
            .expect("receipt lookup")
            .expect("publication receipt exists");
        let receipt: publication::Receipt = serde_json::from_slice(&bytes).expect("valid receipt");
        assert!(matches!(receipt.destination, Destination::Public));
        assert_eq!(
            receipt.record.uri,
            format!("at://{WORLD}/{collection}/{}", receipt.rkey)
        );
        assert!(
            reader
                .get(&keys::repo_record(&world, collection, &receipt.rkey))
                .await
                .expect("public index lookup")
                .is_some()
        );
    }
    assert_eq!(publication::drain(f.handle()).await.expect("second drain").published, 0);
}

struct NeverRead;

impl Records for NeverRead {
    async fn fetch(&self, _: &StrongRef) -> Result<Option<Fetched>, FetchError> {
        panic!("a historical receipt does not read the author repo");
    }
}

struct PausedReadback {
    started: Arc<Notify>,
    resume: Arc<Notify>,
    scene: SceneId,
}

impl Records for PausedReadback {
    async fn fetch(&self, post: &StrongRef) -> Result<Option<Fetched>, FetchError> {
        self.started.notify_one();
        self.resume.notified().await;
        Ok(Some(Fetched {
            public: motet_tenor::admission::PublicFields::default(),
            register: "in-character".into(),
            character: None,
            member_character: None,
            roll: None,
            cid: post.cid.clone(),
            author: Did::new(PLAYER),
            world: Did::new(WORLD),
            scene: self.scene.clone(),
        }))
    }
}

/// Author readback that entered before the cutoff is not authority to commit after it.
#[tokio::test]
async fn cutoff_fences_in_flight_signed_admission_at_the_writer() {
    let f = Fixture::new().await;
    let (_, scene) = open(&f).await;
    let started = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let router = f.router_for(PausedReadback {
        started: Arc::clone(&started),
        resume: Arc::clone(&resume),
        scene: SceneId::new(scene["scene"].as_str().expect("scene result contains key")),
    });
    let request = HttpRequest::post(format!("/xrpc/{ADMIT}"))
        .header("authorization", format!("Bearer {}", f.token(PLAYER, WORLD, ADMIT)))
        .header("content-type", "application/json")
        .body(Body::from(admission("in-flight").to_string()))
        .expect("signed admission request");
    let pending = tokio::spawn(router.oneshot(request));
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("admission reached readback");
    let cutoff = owner_start(&f, "cutoff-race").await;
    assert_eq!(cutoff.publication_before, 0);
    resume.notify_one();
    let rejected = response(pending.await.expect("admission task completes").expect("API response")).await;
    assert_eq!(rejected.0, StatusCode::FORBIDDEN, "{}", rejected.1);
    assert_eq!(
        publication::drain(f.handle())
            .await
            .expect("publication drainage")
            .published,
        0
    );
}

struct InjectValue(Vec<u8>, Vec<u8>);

impl Op for InjectValue {
    type Output = ();
    type Error = SpaceError;

    fn run(self, txn: &mut Txn<'_>) -> impl Future<Output = Result<(), SpaceError>> {
        txn.put(self.0, self.1.into());
        std::future::ready(Ok(()))
    }
}

/// Neither an unrecognized version nor malformed Closing state is permission to write publicly.
#[tokio::test]
async fn unrecognized_or_malformed_policy_fails_closed() {
    let f = Fixture::new().await;
    let world = Did::new(WORLD);
    for value in [b"v999".as_slice(), b"closing-v1:invalid-receipt".as_slice()] {
        f.handle()
            .run(InjectValue(keys::members_only_scenes(&world), value.to_vec()))
            .await
            .expect("test writer response")
            .expect("fixture writes a corrupt row");
        let owner = signed(&f, OWNER, WORLD, START_CLOSING, now()).await;
        assert!(start(&f, owner, "freeze", 0).await.is_err());
        let open = json!({"op":"corrupt-policy","world":WORLD,"title":"no publish"});
        assert!(!f.post(OPEN, open, GM).await.0.is_success());
        assert!(!f.post(ADMIT, admission("corrupt-policy"), PLAYER).await.0.is_success());
    }
}

/// A queue record at the exclusive horizon cannot escape to the public firehose.
#[tokio::test]
async fn publication_rejects_an_intent_at_the_closing_horizon() {
    let f = Fixture::new().await;
    let (_, scene) = open(&f).await;
    let key = scene["scene"].as_str().expect("scene result contains key");
    f.admit(key, PLAYER, "before-horizon").await;
    let cutoff = owner_start(&f, "freeze").await;
    let reader = f.handle().reader();
    let existing = reader
        .get(&keys::publication_queue(0))
        .await
        .expect("queue lookup")
        .expect("decided admission is queued");
    let mut invalid: Value = serde_json::from_slice(&existing).expect("queue record decodes");
    invalid["sequence"] = cutoff.publication_before.into();
    let key = keys::publication_queue(cutoff.publication_before);
    f.handle()
        .run(InjectValue(
            key.clone(),
            serde_json::to_vec(&invalid).expect("fixture intent encodes"),
        ))
        .await
        .expect("test writer response")
        .expect("fixture injects future intent");
    assert!(matches!(
        f.handle()
            .run(publication::Publish { key: key.into() })
            .await
            .expect("publisher response"),
        Err(publication::PublicationError::Queue(publication::QueueError::State(_)))
    ));
    assert_eq!(
        repo::head(reader, &Did::new(WORLD)).await.expect("public head reads"),
        Some(cutoff.initial_public_head)
    );
    let result = publication::drain(f.handle()).await.expect("historical drain");
    assert_eq!((result.published, result.failed), (1, 1));
}
