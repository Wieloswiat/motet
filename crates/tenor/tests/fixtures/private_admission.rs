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
use tokio::sync::Notify;

use super::*;

const POST_COLLECTION: &str = "at.motet.pilot.post";
const ADMISSION_COLLECTION: &str = "at.motet.pilot.admission";
const REVOCATION: &str = "com.atproto.space.notifyCredentialsRevoked";

struct PersonalPds {
    space: SpaceUri,
    signing: KeyData,
    kem: KeyData,
    resolver: DidResolver,
    requests: Mutex<Vec<String>>,
    revoked: Mutex<Vec<String>>,
    tamper: AtomicBool,
    omit_mac: AtomicBool,
    block: AtomicBool,
    started: Notify,
    proceed: Notify,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).expect("signed header").to_str().expect("header text")
}

fn record_cid(value: &Value) -> DaslCid {
    atproto_dasl::cid::compute_cid(&repo::record_from_json(value).expect("fixture encodes"))
}

fn record(scene: &str, rkey: &str) -> Value {
    json!({"$type": POST_COLLECTION,"world":WORLD,"scene":scene,"body":rkey,
           "register":"out-of-character","createdAt":"2026-10-26T00:00:00Z"})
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
    let mut value = record(pds.space.space_key.as_str(), rkey);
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

async fn personal_pds(f: &Fixture, space: SpaceUri) -> (Arc<PersonalPds>, tokio::task::JoinHandle<()>) {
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

fn submit(pds: &PersonalPds, op: &str) -> Value {
    let rkey = atproto_record::tid::Tid::new().to_string();
    let record = record(pds.space.space_key.as_str(), &rkey);
    json!({"world":WORLD,"op":op,"post":{
        "uri":format!("{}/{PLAYER}/{POST_COLLECTION}/{rkey}", pds.space),
        "cid":record_cid(&record).to_string(),
    }})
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

/// The tenor admits a credential-authenticated remote version only into the
/// same Space, rejects tampered content, and stops a read overtaken by removal.
#[tokio::test]
async fn verifies_remote_private_version_and_rechecks_role_before_publication() {
    let f = Fixture::with_scene_policy(true).await;
    let space = open_space(&f).await;
    let (pds, task) = personal_pds(&f, space.clone()).await;
    let reader = f.handle().reader();
    let public_events = reader
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public firehose scan");
    let input = submit(&pds, "admit");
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
    assert_eq!(drained.published, 1);
    let world = Did::new(WORLD);
    let records = spaces::storage::ReadStorage::new(reader, &world)
        .list_records(&space, ADMISSION_COLLECTION, None, 100, true)
        .await
        .expect("private admissions");
    assert_eq!(records.records.len(), 1);
    assert_eq!(
        atproto_dasl::from_slice_to_json(&records.records.first().expect("only admission").value)
            .expect("admission DRISL")["post"],
        input["post"]
    );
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
    let f = Fixture::with_scene_policy(true).await;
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
    let mut f = Fixture::with_scene_policy(true).await;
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
