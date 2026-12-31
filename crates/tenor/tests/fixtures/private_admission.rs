use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use atproto_dasl::Cid as DaslCid;
use atproto_space::SpaceUri;
use atproto_space::credential::verify_space_credential;
use atproto_space::http_signature::{SignedRequest, verify_credential_use};
use atproto_space::kem::decapsulate;
use atproto_space::mac::{MacProfile, parse_mac_request, record_mac_headers};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use tokio::sync::{Notify, oneshot};

use super::*;

const POST_COLLECTION: &str = "at.motet.pilot.post";
const ADMISSION_COLLECTION: &str = "at.motet.pilot.admission";
const REVOCATION: &str = "com.atproto.space.notifyCredentialsRevoked";

pub(super) struct PersonalPds {
    space: SpaceUri,
    roll: Option<Value>,
    pub(super) voice: Mutex<Option<Value>>,
    signing: KeyData,
    kem: KeyData,
    resolver: DidResolver,
    requests: Mutex<Vec<String>>,
    revoked: Mutex<Vec<String>>,
    tamper: AtomicBool,
    omit_mac: AtomicBool,
    pub(super) block: AtomicBool,
    pub(super) started: Notify,
    pub(super) proceed: Notify,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).expect("signed header").to_str().expect("header text")
}

fn record_cid(value: &Value) -> DaslCid {
    atproto_dasl::cid::compute_cid(&repo::record_from_json(value).expect("fixture encodes"))
}

fn record(pds: &PersonalPds, rkey: &str) -> Value {
    let mut value = json!({"$type": POST_COLLECTION,"world":WORLD,"scene":pds.space.space_key.as_str(),"body":rkey,
           "register":"out-of-character","createdAt":"2026-10-26T00:00:00Z"});
    if let Some(voice) = pds.voice.lock().expect("post voice").as_ref() {
        value
            .as_object_mut()
            .expect("post")
            .extend(voice.as_object().expect("character fields").clone());
    }
    if let Some(roll) = &pds.roll {
        value.as_object_mut().expect("post").insert("roll".into(), roll.clone());
    }
    value
}

async fn read(
    State(pds): State<Arc<PersonalPds>>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let authorization = header(&headers, "authorization");
    let token = authorization
        .strip_prefix("Atproto-Space-Credential ")
        .expect("no OAuth or bearer credential on the PDS read");
    let claims =
        verify_space_credential(token, WORLD, &pds.space, &pds.signing).expect("World signs its own Space credential");
    let audience = header(&headers, "atproto-space-audience");
    assert_eq!(audience, PLAYER);
    verify_credential_use(
        &SignedRequest {
            authorization,
            audience,
            signature_input: header(&headers, "signature-input"),
            signature: header(&headers, "signature"),
        },
        &claims.cnf.kid,
    )
    .expect("holding the bearer alone is insufficient");
    assert_eq!(query.get("space"), Some(&pds.space.to_string()));
    assert_eq!(query.get("repo").map(String::as_str), Some(PLAYER));
    assert_eq!(query.get("collection").map(String::as_str), Some(POST_COLLECTION));
    let rkey = query.get("rkey").expect("read names the record key");
    pds.requests.lock().expect("fixture lock").push(claims.jti);
    if pds.block.swap(false, Ordering::SeqCst) {
        pds.started.notify_one();
        pds.proceed.notified().await;
    }
    let mut value = record(&pds, rkey);
    let cid = record_cid(&value);
    let uri = format!("{}/{PLAYER}/{POST_COLLECTION}/{rkey}", pds.space);
    let request = parse_mac_request(Some(header(&headers, "accept-signature")), MacProfile::Record)
        .expect("valid MAC request")
        .expect("a record MAC was requested");
    let secret = decapsulate(&pds.kem, &request.key_share).expect("this author owns the KEM key");
    let mac = record_mac_headers(&uri, &cid, &request, &secret).expect("compute record MAC");
    if pds.tamper.swap(false, Ordering::SeqCst) {
        *value.get_mut("body").expect("fixture has a body") = "different bytes despite the claimed CID".into();
    }
    let mut response = Json(json!({"uri":uri,"cid":cid.to_string(),"value":value})).into_response();
    for (name, value) in [
        (mac.covered_name, mac.covered),
        ("signature-input", mac.signature_input),
        ("signature", mac.signature),
    ] {
        response
            .headers_mut()
            .insert(name, value.parse().expect("MAC header value"));
    }
    if pds.omit_mac.swap(false, Ordering::SeqCst) {
        response.headers_mut().remove("signature");
    }
    response
}

async fn revoke(State(pds): State<Arc<PersonalPds>>, headers: HeaderMap, Json(input): Json<Value>) -> StatusCode {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    let token = header(&headers, "authorization")
        .strip_prefix("Bearer ")
        .expect("service auth");
    let caller = motet_xrpc::service_auth::verify(token, &pds.resolver, |aud| aud == PLAYER, REVOCATION, now)
        .await
        .expect("signed revocation to the repo host");
    assert!(matches!(caller, motet_xrpc::Caller::Service { did, .. } if did == WORLD));
    let space = pds.space.to_string();
    assert_eq!(input.get("space").and_then(Value::as_str), Some(space.as_str()));
    let ids = input
        .get("credentials")
        .and_then(Value::as_array)
        .expect("revocation JTIs");
    pds.revoked
        .lock()
        .expect("fixture lock")
        .extend(ids.iter().map(|id| id.as_str().expect("JTI").to_owned()));
    StatusCode::OK
}

pub(super) async fn personal_pds(f: &Fixture, space: SpaceUri) -> (Arc<PersonalPds>, tokio::task::JoinHandle<()>) {
    author_pds(f, space, None).await
}

async fn author_pds(
    f: &Fixture,
    space: SpaceUri,
    roll: Option<Value>,
) -> (Arc<PersonalPds>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("test PDS binds");
    let endpoint = format!("http://{}", listener.local_addr().expect("PDS address"));
    let signing = f
        .handle()
        .reader()
        .key(&Did::new(WORLD), Purpose::Signing)
        .await
        .expect("read World key")
        .expect("World signing key");
    let signing = to_public(&signing).expect("World public key");
    let kem = generate_key(KeyType::P256Private).expect("author KEM");
    let multikey = |key: &KeyData, did, fragment| {
        let public = to_public(key).expect("public key").to_string();
        json!({"id":format!("{did}#{fragment}"),"controller":did,"type":"Multikey","publicKeyMultibase":public.strip_prefix("did:key:").expect("public multikey")})
    };
    f.plc.set_document(PLAYER, json!({"id":PLAYER,"verificationMethod":[multikey(&f.signing,PLAYER,"atproto"),multikey(&kem,PLAYER,"atproto_kem")],
        "service":[{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":endpoint}]}));
    let world_key = signing.to_string();
    f.plc.set_document(
        WORLD,
        json!({"id":WORLD,"verificationMethod":[{"id":format!("{WORLD}#atproto"),"controller":WORLD,
        "type":"Multikey","publicKeyMultibase":world_key.strip_prefix("did:key:").expect("World multikey")}]}),
    );
    let pds = Arc::new(PersonalPds {
        space,
        roll,
        voice: Mutex::default(),
        signing,
        kem,
        resolver: DidResolver::new(f.fetcher.clone(), f.plc.origin()),
        requests: Mutex::default(),
        revoked: Mutex::default(),
        tamper: AtomicBool::new(false),
        omit_mac: AtomicBool::new(false),
        block: AtomicBool::new(false),
        started: Notify::new(),
        proceed: Notify::new(),
    });
    let router = Router::new()
        .route("/xrpc/com.atproto.space.getRecord", get(read))
        .route(&format!("/xrpc/{REVOCATION}"), post(revoke))
        .with_state(Arc::clone(&pds));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.expect("test PDS serves") });
    (pds, task)
}

pub(super) fn submit(pds: &PersonalPds, op: &str) -> Value {
    let rkey = atproto_record::tid::Tid::new().to_string();
    let record = record(pds, &rkey);
    json!({"world":WORLD,"op":op,"post":{
        "uri":format!("{}/{PLAYER}/{POST_COLLECTION}/{rkey}", pds.space),
        "cid":record_cid(&record).to_string(),
    }})
}

pub(super) async fn members_play() -> Fixture {
    let mut f = Fixture::with_hosting(true, ProfileInput::default(), true).await;
    f.members_play = true;
    f
}

async fn open_space(f: &Fixture) -> SpaceUri {
    let scene = f
        .open_members(private_input("open"), &f.token(GM, WORLD, OPEN_MEMBERS))
        .await
        .expect("open private scene");
    format!(
        "at:space/{WORLD}/{MEMBERS_SPACE_TYPE}/{}",
        scene.get("scene").and_then(Value::as_str).expect("scene TID")
    )
    .parse()
    .expect("scene URI")
}

/// A player can bypass the composer. Only the authenticated Space record
/// can select one of their own roles, not another player's or a public URI.
#[tokio::test]
async fn private_admission_checks_the_verified_character_against_this_scene() {
    let f = members_play().await;
    let own = member_characters::create(&f, PLAYER, "Tern").await;
    let other = member_characters::create(&f, GM, "Raven").await;
    let mut input = private_input("roles");
    input["memberCharacters"] = json!([
        {"id":own["id"],"revision":own["revision"]},
        {"id":other["id"],"revision":other["revision"]}
    ]);
    let (status, opened) = f.post(OPEN_MEMBERS, input, GM).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space).await;
    for (op, voice) in [
        ("missing", json!({"register":"in-character"})),
        (
            "foreign",
            json!({"register":"in-character", "memberCharacter":other["id"]}),
        ),
        ("aside", json!({"memberCharacter":own["id"]})),
        (
            "mixed",
            json!({"register":"in-character", "memberCharacter":own["id"],
            "character":format!("at://{PLAYER}/at.motet.pilot.character/3jzfcijpj2z2a")}),
        ),
    ] {
        *pds.voice.lock().unwrap() = Some(voice);
        let (_, reply) = f.post(ADMIT, submit(&pds, op), PLAYER).await;
        assert_eq!(reply["reason"], "InvalidCharacter", "{op}: {reply}");
    }
    *pds.voice.lock().unwrap() = Some(json!({"register":"in-character","memberCharacter":own["id"]}));
    let (_, reply) = f.post(ADMIT, submit(&pds, "own"), PLAYER).await;
    assert_eq!(reply["published"], true, "{reply}");
    assert_eq!(reply["seq"], 0);
    task.abort();
}

async fn reject_wrong_proofs(f: &Fixture, pds: &PersonalPds, input: &Value) {
    let mut other_version = submit(pds, "other-version");
    *other_version.pointer_mut("/post/cid").expect("new post CID") =
        input.pointer("/post/cid").expect("old post CID").clone();
    let answer = f.post(ADMIT, other_version, PLAYER).await.1;
    assert_eq!(answer.get("status").and_then(Value::as_str), Some("pending"));

    for (flag, op) in [(&pds.tamper, "tampered"), (&pds.omit_mac, "missing-mac")] {
        flag.store(true, Ordering::SeqCst);
        let answer = f.post(ADMIT, submit(pds, op), PLAYER).await.1;
        assert_eq!(answer.get("status").and_then(Value::as_str), Some("pending"));
    }
}

pub(super) struct QueuePrivate {
    pub(super) op: &'static str,
    pub(super) post: Value,
}

impl Op for QueuePrivate {
    type Output = bytes::Bytes;
    type Error = motet_tenor::publication::QueueError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let world = Did::new(WORLD);
        let op = motet_rules::OperationId::new(format!("{PLAYER}/{}", self.op));
        let uri = self.post.get("uri").and_then(Value::as_str).expect("fixture URI");
        let cid = self.post.get("cid").and_then(Value::as_str).expect("fixture CID");
        let space_record = atproto_space::RecordUri::parse(uri).expect("private fixture record");
        let outcome = txn
            .command(
                world.clone(),
                op.clone(),
                motet_rules::world::Command::Admit {
                    post: ReadBack {
                        author: Did::new(PLAYER),
                        scene: SceneId::new(space_record.space.space_key.as_str()),
                        post: StrongRef::new(RecordUri::new(uri), Cid::new(cid)),
                    },
                    replaces: None,
                },
            )
            .await?
            .expect("fixture rules command");
        assert!(matches!(outcome, motet_rules::world::Outcome::Admitted(_)));
        let position = txn
            .get(&keys::publication_operation(&world, &op))
            .await?
            .expect("durable publication index");
        let position = u64::from_be_bytes(position.as_ref().try_into().expect("publication position"));
        Ok(keys::publication_queue(position).into())
    }
}

struct ObservePrivateDeletion(RecordUri);

impl Op for ObservePrivateDeletion {
    type Output = ();
    type Error = motet_tenor::publication::QueueError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), Self::Error> {
        let outcome = txn
            .command(
                Did::new(WORLD),
                motet_rules::OperationId::new("fixture-deletion"),
                motet_rules::world::Command::ObserveDeletion { post: self.0 },
            )
            .await?
            .expect("fixture rules command");
        assert!(matches!(outcome, motet_rules::world::Outcome::Closed(_)));
        Ok(())
    }
}

struct ReplaceRow {
    key: Vec<u8>,
    value: bytes::Bytes,
}

impl Op for ReplaceRow {
    type Output = ();
    type Error = std::convert::Infallible;

    fn run(self, txn: &mut Txn<'_>) -> impl Future<Output = Result<(), Self::Error>> {
        txn.put(self.key, self.value);
        std::future::ready(Ok(()))
    }
}

/// Removing the play opt-in must not switch existing private scenes to
/// unrestricted author PDS reads, even for a current cast member.
#[tokio::test]
async fn disabling_play_blocks_private_admission_before_minting_a_credential() {
    let mut f = members_play().await;
    let (pds, task) = personal_pds(&f, open_space(&f).await).await;
    let request = submit(&pds, "disabled");
    f.members_play = false;
    f.reopen().await;
    assert_eq!(f.post(ADMIT, request.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    assert!(pds.requests.lock().expect("fixture lock").is_empty());
    let credentials = keys::space_credentials(&Did::new(WORLD));
    let issued = f
        .handle()
        .reader()
        .scan(&credentials, None, 1)
        .await
        .expect("credential ledger");
    assert_eq!(issued.len(), 0);

    f.members_play = true;
    let (status, reply) = f.post(ADMIT, request, PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["published"], true);
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);
    task.abort();
}

/// A positive publication acknowledgement has a World-owned admission even
/// when the periodic publisher has never run.
#[tokio::test]
async fn signed_private_ack_follows_its_world_publication() {
    let mut f = members_play().await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let request = submit(&pds, "before-read");
    let mut unrelated = request["post"].clone();
    unrelated["uri"] = json!(
        atproto_space::RecordUri::new(
            space.clone(),
            PLAYER.into(),
            POST_COLLECTION.into(),
            atproto_record::tid::Tid::new().to_string(),
        )
        .to_string()
    );
    let queued = f
        .handle()
        .run(QueuePrivate {
            op: "unrelated",
            post: unrelated,
        })
        .await
        .expect("writer response")
        .expect("unrelated queued decision");
    let (status, acknowledged) = f.post(ADMIT, request.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert_eq!(acknowledged["status"], "admitted");
    let record = assert_private_place(&f, &space, &request, &acknowledged).await;
    assert_eq!(acknowledged["published"], true);
    assert!(f.handle().reader().get(&queued).await.expect("queue lookup").is_some());

    // Reopen the writer and retry the exact request with a fresh token. The
    // World record's key/CID and author's read count cannot change.
    f.reopen().await;
    let (status, recovered) = f.post(ADMIT, request.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    assert_eq!(recovered, acknowledged);
    assert_eq!(assert_private_place(&f, &space, &request, &recovered).await, record);
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);
    task.abort();
}

struct HoldWriter(oneshot::Receiver<()>);

impl Op for HoldWriter {
    type Output = ();
    type Error = oneshot::error::RecvError;

    async fn run(self, _txn: &mut Txn<'_>) -> Result<(), Self::Error> {
        self.0.await
    }
}

/// The decision can commit before the release check times out or loses
/// membership. Neither case may disclose the place or imply a refusal.
#[tokio::test]
async fn an_unconfirmed_private_release_preserves_the_original_decision() {
    let f = members_play().await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let input = submit(&pds, "release");
    let handle = f.handle();
    handle
        .run(QueuePrivate {
            op: "release",
            post: input["post"].clone(),
        })
        .await
        .unwrap()
        .unwrap();
    for remove in [false, true] {
        let payload = bytes::Bytes::from(serde_json::to_vec(&input).unwrap());
        let (entered, authenticated) = oneshot::channel();
        let body = Body::from_stream(futures::stream::once(async move {
            entered.send(()).unwrap();
            Ok::<_, std::convert::Infallible>(payload)
        }));
        let request = Request::post(format!("/xrpc/{ADMIT}"))
            .header("authorization", format!("Bearer {}", f.token(PLAYER, WORLD, ADMIT)))
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let mut retry = std::pin::pin!(f.router().oneshot(request));
        // Poll through dispatch to the receipt lookup. Stop polling while
        // the next writer operation runs, before the completion can queue.
        tokio::select! {
            biased;
            early = &mut retry => panic!("early reply: {:?}", early.unwrap().status()),
            result = authenticated => result.unwrap(),
        }
        let reply = if remove {
            crate::turns::remove_player(&f).await;
            retry.await.unwrap()
        } else {
            // Fence the lookup before blocking the next batch.
            handle
                .run(CheckCast {
                    scene: space.space_key.to_string(),
                    author: PLAYER,
                })
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let (release, wait) = oneshot::channel();
            let mut hold = std::pin::pin!(handle.run(HoldWriter(wait)));
            assert!(futures::poll!(&mut hold).is_pending());
            tokio::time::pause();
            assert!(futures::poll!(&mut retry).is_pending());
            tokio::time::advance(Duration::from_secs(6)).await;
            let reply = tokio::time::timeout(Duration::from_secs(1), retry)
                .await
                .unwrap()
                .unwrap();
            tokio::time::resume();
            release.send(()).unwrap();
            hold.await.unwrap().unwrap();
            reply
        };
        assert_eq!(reply.headers()["cache-control"], "private, no-store");
        let (status, error) = response(reply).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{error}");
        assert_eq!(error["error"], "UpstreamFailure");
        for field in ["status", "epoch", "seq", "published"] {
            assert!(error.get(field).is_none());
        }
    }
    assert_eq!(f.post(ADMIT, input.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    f.admin(vec![write(
        "group.opensocial.membership",
        PLAYER,
        &membership(PLAYER, &["player", spaces::WORLD_MEMBER_ROLE]),
    )])
    .await;
    let (status, recovered) = f.post(ADMIT, input.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    assert_eq!(recovered["published"], true);
    assert_private_place(&f, &space, &input, &recovered).await;
    assert!(pds.requests.lock().unwrap().is_empty());
    task.abort();
}

/// A worker-published record can attest an old decision, while a corrupted
/// receipt must not make an authenticated replay report success or publish again.
#[tokio::test]
async fn signed_private_replay_checks_the_workers_exact_receipt() {
    let mut f = members_play().await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let request = submit(&pds, "worker-won");
    let handle = f.handle();
    let key = handle
        .run(QueuePrivate {
            op: "worker-won",
            post: request["post"].clone(),
        })
        .await
        .expect("writer response")
        .expect("prior decision is queued");
    assert!(
        handle
            .run(motet_tenor::publication::Publish { key })
            .await
            .expect("worker reaches writer")
            .expect("worker publishes prior decision")
    );
    let raw = Request::post(format!("/xrpc/{ADMIT}"))
        .header("authorization", format!("Bearer {}", f.token(PLAYER, WORLD, ADMIT)))
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&request).expect("signed retry body")))
        .expect("signed retry");
    let reply = f.router().oneshot(raw).await.expect("signed retry reaches the writer");
    assert_eq!(reply.status(), StatusCode::OK);
    // The consumer never sees the body, even though tenor completed the RPC.
    drop(reply);
    f.reopen().await;
    let (status, acknowledged) = f.post(ADMIT, request.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{acknowledged}");
    assert_eq!(acknowledged["published"], true);
    let original = assert_private_place(&f, &space, &request, &acknowledged).await;
    let key = keys::publication(0);
    let handle = f.handle();
    let receipt_bytes = handle
        .reader()
        .get(&key)
        .await
        .expect("receipt read")
        .expect("worker receipt");
    let mut receipt: Value = serde_json::from_slice(&receipt_bytes).expect("worker receipt JSON");
    receipt["record"]["cid"] = json!(record_cid(&json!({"different": "version"})).to_string());
    handle
        .run(ReplaceRow {
            key,
            value: serde_json::to_vec(&receipt).expect("fixture JSON").into(),
        })
        .await
        .expect("writer response")
        .expect("inject corrupt receipt");
    let (status, rejected) = f.post(ADMIT, request.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(rejected.get("published").is_none());
    assert_eq!(rejected["error"], "InternalServerError");
    assert_eq!(
        assert_private_place(&f, &space, &request, &acknowledged).await,
        original
    );
    assert!(pds.requests.lock().expect("fixture lock").is_empty());
    task.abort();
}

struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut *self.0.lock().expect("capture lock"), bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Even parser errors for private queue entries must not send protected bytes
/// to HTTP diagnostics or publisher logs. The unreadable intent stays queued.
#[tokio::test]
async fn corrupt_private_publication_does_not_log_its_value() {
    use tracing::instrument::WithSubscriber as _;

    const PRIVATE_VALUE: &str = "fixture-private-scene-value-never-in-logs";
    let f = members_play().await;
    let (pds, task) = personal_pds(&f, open_space(&f).await).await;
    let request = submit(&pds, "bad-queue-value");
    let handle = f.handle();
    let key = handle
        .run(QueuePrivate {
            op: "bad-queue-value",
            post: request["post"].clone(),
        })
        .await
        .expect("writer response")
        .expect("prior decision is queued");
    let entry = handle
        .reader()
        .get(&key)
        .await
        .expect("queue read")
        .expect("the intent");
    let mut invalid: Value = serde_json::from_slice(&entry).expect("queue JSON");
    // An unrecognized enum variant is included in serde's error text.
    invalid["destination"] = json!(PRIVATE_VALUE);
    handle
        .run(ReplaceRow {
            key: key.to_vec(),
            value: serde_json::to_vec(&invalid).expect("fixture JSON").into(),
        })
        .await
        .expect("writer response")
        .expect("inject unreadable intent");
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let written = Arc::clone(&bytes);
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || Capture(Arc::clone(&written)))
        .finish();
    let ((status, body), drained) = async {
        let reply = f.post(ADMIT, request, PLAYER).await;
        let drained = motet_tenor::publication::drain(handle).await.expect("publisher pass");
        (reply, drained)
    }
    .with_subscriber(subscriber)
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["error"], "InternalServerError");
    assert!(!body.to_string().contains(PRIVATE_VALUE));
    assert_eq!((drained.published, drained.failed), (0, 1));
    let logs = String::from_utf8(std::mem::take(&mut *bytes.lock().expect("capture lock"))).expect("trace UTF-8");
    assert!(!logs.contains(PRIVATE_VALUE), "private payload leaked into logs");
    assert!(logs.contains("private admission publication failed"));
    assert!(logs.contains("publication remains queued"));
    assert_eq!(logs.matches("invalid_record").count(), 2);
    assert!(handle.reader().get(&key).await.expect("queue read").is_some());
    task.abort();
}

/// A prior unpublished closing cannot roll back a new admission or be
/// published on behalf of the submitter. The recovering worker can finish
/// both, with a replay then attesting the new admission rather than the old.
#[tokio::test]
async fn signed_private_decision_survives_blocked_publication() {
    let mut f = members_play().await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let request = submit(&pds, "recreated");
    let handle = f.handle();
    handle
        .run(QueuePrivate {
            op: "original",
            post: request["post"].clone(),
        })
        .await
        .expect("writer response")
        .expect("first version queued");
    let uri = RecordUri::new(request["post"]["uri"].as_str().expect("fixture URI"));
    handle
        .run(ObservePrivateDeletion(uri))
        .await
        .expect("writer response")
        .expect("deletion queued");
    let (status, decision) = f.post(ADMIT, request.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{decision}");
    assert_eq!(decision["status"], "admitted");
    assert!(decision.get("published").is_none());
    for position in 0..3 {
        assert!(
            handle
                .reader()
                .get(&keys::publication_queue(position))
                .await
                .expect("queued")
                .is_some()
        );
        assert!(
            handle
                .reader()
                .get(&keys::publication(position))
                .await
                .expect("not published")
                .is_none()
        );
    }
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);
    f.reopen().await;
    for position in 0..3 {
        let key = keys::publication_queue(position).into();
        assert!(
            f.handle()
                .run(motet_tenor::publication::Publish { key })
                .await
                .expect("worker reaches writer")
                .expect("worker recovers exact intent")
        );
    }
    let (status, affirmed) = f.post(ADMIT, request, PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{affirmed}");
    assert_eq!(affirmed["published"], true);
    assert_eq!(affirmed["epoch"], decision["epoch"]);
    assert_eq!(affirmed["seq"], decision["seq"]);
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);
    task.abort();
}

async fn assert_private_place(f: &Fixture, space: &SpaceUri, request: &Value, response: &Value) -> String {
    let world = Did::new(WORLD);
    let records = spaces::storage::ReadStorage::new(f.handle().reader(), &world)
        .list_records(space, ADMISSION_COLLECTION, None, 2, true)
        .await
        .expect("committed private World admissions");
    assert_eq!(
        records.records.len(),
        1,
        "signed admission acknowledged before its World publication"
    );
    let record = records.records.first().expect("the one World admission");
    let value = atproto_dasl::from_slice_to_json(&record.value).expect("World admission DRISL");
    assert_eq!(value.get("post"), request.get("post"));
    assert_eq!(value.get("author").and_then(Value::as_str), Some(PLAYER));
    assert_eq!(
        value.get("place"),
        Some(&json!({"epoch": response["epoch"], "seq": response["seq"]}))
    );
    record.cid.clone()
}

/// A valid MAC authenticates the author, not their claimed result. A lenient
/// decoder that ignored extra fields could admit forged faces and totals.
#[tokio::test]
async fn even_a_mac_verified_post_cannot_supply_the_private_result() {
    let f = members_play().await;
    let space = open_space(&f).await;
    let forged = json!({"count":1,"sides":20,"modifier":0,"faces":[20],"total":20});
    let (pds, task) = author_pds(&f, space.clone(), Some(forged)).await;
    let (status, reply) = f.post(ADMIT, submit(&pds, "forged"), PLAYER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["status"], "pending");
    let records = spaces::storage::ReadStorage::new(f.handle().reader(), &Did::new(WORLD))
        .list_records(&space, ADMISSION_COLLECTION, None, 1, true)
        .await
        .unwrap();
    assert_eq!(records.records.len(), 0);
    task.abort();
}

/// The tenor admits a credential-authenticated remote version and its roll
/// only into the same Space. RPC fields and a stale grant cannot choose dice.
#[tokio::test]
async fn verifies_remote_private_version_and_rechecks_role_before_publication() {
    let f = members_play().await;
    let space = open_space(&f).await;
    let roll = json!({"count":2,"sides":6,"modifier":5});
    let (pds, task) = author_pds(&f, space.clone(), Some(roll)).await;
    let reader = f.handle().reader();
    let public_events = reader
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public firehose scan");
    let mut input = submit(&pds, "admit");
    // Extra fields in the RPC cannot choose a different roll or outcome.
    input["roll"] = json!({"count":1,"sides":20,"modifier":0,"faces":[20],"total":20});
    for token in [
        f.token(MEMBER, WORLD, ADMIT),
        f.token(PLAYER, WORLD, OPEN),
        f.token(PLAYER, PLAYER, ADMIT),
    ] {
        assert!(!f.post_token(ADMIT, input.clone(), &token).await.0.is_success());
    }
    let mut replace = input.clone();
    replace["replaces"] = input["post"]["cid"].clone();
    assert_eq!(f.post(ADMIT, replace, PLAYER).await.0, StatusCode::BAD_REQUEST);
    assert!(pds.requests.lock().expect("fixture lock").is_empty());
    let token = f.token(PLAYER, WORLD, ADMIT);
    let (status, admitted) = f.post_token(ADMIT, input.clone(), &token).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["status"], "admitted");
    assert!(admitted.get("roll").is_none());
    assert_eq!(
        f.post_token(ADMIT, input.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(ADMIT, input.clone(), PLAYER).await.1, admitted);
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);

    reject_wrong_proofs(&f, &pds, &input).await;

    pds.block.store(true, Ordering::SeqCst);
    let remove = async {
        tokio::time::timeout(Duration::from_secs(3), pds.started.notified())
            .await
            .expect("read reaches PDS");
        f.handle()
            .run(UpdateMembers(vec![SpaceWrite {
                action: OpAction::Delete,
                collection: WRITE_MEMBERSHIP.into(),
                rkey: PLAYER.into(),
                value: None,
                swap: None,
            }]))
            .await
            .expect("remove reaches writer")
            .expect("role removed");
        pds.proceed.notify_one();
    };
    let ((status, message), ()) = tokio::join!(f.post(ADMIT, submit(&pds, "removed"), PLAYER), remove);
    assert_eq!(status, StatusCode::FORBIDDEN, "{message}");
    assert_eq!(f.post(ADMIT, input.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    let drained = motet_tenor::publication::drain(f.handle())
        .await
        .expect("drain admissions");
    // The API already completed its own publication. Recovery finds no work.
    assert_eq!(drained.published, 0);
    let world = Did::new(WORLD);
    let records = spaces::storage::ReadStorage::new(reader, &world)
        .list_records(&space, ADMISSION_COLLECTION, None, 100, true)
        .await
        .expect("private admissions");
    assert_eq!(records.records.len(), 1);
    let admission = atproto_dasl::from_slice_to_json(&records.records.first().expect("only admission").value)
        .expect("admission DRISL");
    assert_eq!(admission["post"], input["post"]);
    let result: motet_lexicons::at_motet_pilot_dicedefs::Result =
        serde_json::from_value(admission["roll"].clone()).expect("private roll");
    let request = serde_json::from_value(pds.roll.clone().expect("author requested a roll")).unwrap();
    assert!(result.matches_request(&request));
    let public = reader
        .scan(&keys::repo_records(&world, Some(ADMISSION_COLLECTION)), None, 1)
        .await
        .expect("public records");
    assert_eq!(public, []);

    assert_eq!(
        reader
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("public firehose scan"),
        public_events
    );
    spaces::notify::deliver_due(f.handle(), &f.fetcher, &pds.resolver)
        .await
        .expect("deliver queued revocations");
    let mut actual = pds.revoked.lock().expect("fixture lock").clone();
    let mut expected = pds.requests.lock().expect("fixture lock").clone();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
    task.abort();
}

/// Concurrent requests must not give the repo another grant for the same
/// operation or service token, and failed verification must not spend either.
#[tokio::test]
async fn concurrent_private_admissions_share_one_live_read() {
    let f = members_play().await;
    let (pds, task) = personal_pds(&f, open_space(&f).await).await;
    let input = submit(&pds, "overlap");
    let token = f.token(PLAYER, WORLD, ADMIT);
    pds.block.store(true, Ordering::SeqCst);
    pds.tamper.store(true, Ordering::SeqCst);
    let compete = async {
        tokio::time::timeout(Duration::from_secs(3), pds.started.notified())
            .await
            .expect("first PDS read started");
        let different_token = f.token(PLAYER, WORLD, ADMIT);
        for (request, competing_token) in [
            (input.clone(), &token),
            (input.clone(), &different_token),
            (submit(&pds, "different-op"), &token),
        ] {
            let (status, response) = f.post_token(ADMIT, request, competing_token).await;
            assert_eq!(status, StatusCode::OK, "{response}");
            assert_eq!(response["status"], "pending");
            assert_eq!(pds.requests.lock().expect("fixture lock").len(), 1);
        }
        pds.proceed.notify_one();
    };
    let ((status, failed), ()) = tokio::join!(f.post_token(ADMIT, input.clone(), &token), compete);
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(failed["status"], "pending");
    let (status, admitted) = f.post_token(ADMIT, input, &token).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["status"], "admitted");
    assert_eq!(pds.requests.lock().expect("fixture lock").len(), 2);
    task.abort();
}

/// A crashed caller's reservation expires even before its durable notification
/// runs. Both the cancelled and replacement grants are retired after restart.
#[tokio::test]
async fn cancelled_private_admission_retires_its_grant_after_restart() {
    let mut f = members_play().await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space).await;
    pds.block.store(true, Ordering::SeqCst);
    let input = submit(&pds, "cancel");
    let token = f.token(PLAYER, WORLD, ADMIT);
    {
        let request = f.post_token(ADMIT, input.clone(), &token);
        tokio::select! {
            response = request => panic!("the PDS never released the read: {response:?}"),
            reached = tokio::time::timeout(Duration::from_secs(3), pds.started.notified()) => reached.expect("read reaches PDS"),
        }
    }
    pds.proceed.notify_one();
    f.reopen().await;
    assert_eq!(
        motet_tenor::publication::drain(f.handle())
            .await
            .expect("drain admissions")
            .published,
        0
    );
    // No notifier runs on this fixture until explicitly driven below.
    tokio::time::sleep(Duration::from_secs(10)).await;
    let (status, retried) = f.post_token(ADMIT, input, &token).await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried["status"], "admitted");
    spaces::notify::deliver_due(f.handle(), &f.fetcher, &pds.resolver)
        .await
        .expect("both revocation notices survive");
    let mut revoked = pds.revoked.lock().expect("fixture lock").clone();
    let mut minted = pds.requests.lock().expect("fixture lock").clone();
    assert_eq!(minted.len(), 2);
    revoked.sort_unstable();
    minted.sort_unstable();
    assert_eq!(revoked, minted);
    task.abort();
}
