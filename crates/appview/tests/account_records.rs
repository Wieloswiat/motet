//! Drive the real session, router and outbox against a loopback account host.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use atproto_identity::traits::IdentityResolver;
use axum::body::{Body, to_bytes};
use axum::extract::{Query, State};
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{Duration, Utc};
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use motet_appview::auth::{self, pds::Grant, store::SessionStore};
use motet_appview::writes::client::Client;
use motet_appview::{MIGRATOR, api, outbox};
use motet_net::identity::DidResolver;
use motet_net::{Fetcher, Policy};
use motet_xrpc::Caller;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;
use tokio::sync::oneshot;
use tower::ServiceExt as _;

const AUTHOR: &str = "did:plc:abcdefghijklmnopqrstuvwx";
const POST: &str = "at.motet.pilot.post";
const CHARACTER: &str = "at.motet.pilot.character";
const THEME: &str = "at.motet.pilot.theme";
const KEY: &str = "3jzfcijpj2z2a";
const ORIGIN: &str = "https://motet.example";

fn published(body: &str) -> Value {
    post_at(KEY, "did:web:world.example", body)
}

fn post_at(key: &str, world: &str, body: &str) -> Value {
    let value = json!({"$type": POST, "body": body, "world":world, "scene":"bay",
        "register":"out-of-character", "createdAt":"2026-01-01T00:00:00Z"});
    let cid = atproto_dasl::compute_cid_from_json(&value)
        .expect("compute fixture post CID")
        .to_string();
    json!({"uri":format!("at://{AUTHOR}/{POST}/{key}"), "cid":cid, "value":value})
}

#[derive(Default)]
enum Directory {
    #[default]
    Current,
    Unavailable,
    Ambiguous,
    Moved,
    MoveOnUpload,
    MoveOnWrite,
    MoveOnList,
    MoveOnRead,
    MoveOnDelete,
    MoveOnAbsence,
}

#[derive(Default)]
struct Host {
    origin: String,
    collection: &'static str,
    directory: Directory,
    pause: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
    requests: usize,
    redirected: usize,
    page: Option<Value>,
    current: Option<Value>,
    concurrent_edit: Option<Value>,
    deletes: Vec<Value>,
}

type Repo = Arc<Mutex<Host>>;

async fn document(State(repo): State<Repo>) -> Response {
    let pause = repo.lock().expect("check for a delayed lookup").pause.take();
    if let Some((reached, resume)) = pause {
        reached.send(()).expect("report DID lookup");
        resume.await.expect("resume DID lookup");
    }
    let host = repo.lock().expect("read account directory");
    let service =
        |id: &str, endpoint: &str| json!({"id":id,"type":"AtprotoPersonalDataServer","serviceEndpoint":endpoint});
    let current = service("#atproto_pds", &host.origin);
    let moved = service(&format!("{AUTHOR}#atproto_pds"), &format!("{}/moved", host.origin));
    let services = match host.directory {
        Directory::Unavailable => return StatusCode::BAD_GATEWAY.into_response(),
        Directory::Ambiguous => vec![current, moved],
        Directory::Moved => vec![moved],
        _ => vec![current],
    };
    drop(host);
    Json(json!({"id":AUTHOR,"service":services})).into_response()
}

async fn redirected(State(repo): State<Repo>) -> StatusCode {
    repo.lock().expect("record redirected request").redirected += 1;
    StatusCode::UNAUTHORIZED
}

async fn list(State(repo): State<Repo>, Query(params): Query<HashMap<String, String>>) -> Response {
    assert_eq!(params.get("repo").map(String::as_str), Some(AUTHOR));
    let mut host = repo.lock().expect("list fixture records");
    assert_eq!(params.get("collection").map(String::as_str), Some(host.collection));
    if host.collection == POST {
        assert_eq!(params.get("cursor").map(String::as_str), Some("next+/="));
        assert_eq!(params.get("limit").map(String::as_str), Some("10"));
        assert_eq!(params.len(), 4);
    } else {
        assert_eq!(params.get("limit").map(String::as_str), Some("20"));
        assert_eq!(params.len(), 3);
    }
    host.requests += 1;
    if matches!(host.directory, Directory::MoveOnList) {
        host.directory = Directory::Moved;
    }
    let page = host.page.clone().unwrap_or_else(|| json!({"records":[host.current]}));
    drop(host);
    ([("dpop-nonce", "fixture")], Json(page)).into_response()
}

async fn read(State(repo): State<Repo>, Query(params): Query<HashMap<String, String>>) -> Response {
    assert_eq!(params.get("repo").map(String::as_str), Some(AUTHOR));
    assert_eq!(params.get("rkey").map(String::as_str), Some(KEY));
    assert_eq!(params.len(), 3);
    let mut host = repo.lock().expect("read fixture record");
    assert_eq!(params.get("collection").map(String::as_str), Some(host.collection));
    host.requests += 1;
    if matches!(host.directory, Directory::MoveOnRead)
        || (matches!(host.directory, Directory::MoveOnAbsence) && host.current.is_none())
    {
        host.directory = Directory::Moved;
    }
    let current = host.current.clone();
    drop(host);
    let (status, record) = current.map_or_else(
        || (StatusCode::NOT_FOUND, json!({"error":"RecordNotFound"})),
        |record| (StatusCode::OK, record),
    );
    (status, [("dpop-nonce", "fixture")], Json(record)).into_response()
}

async fn delete(State(repo): State<Repo>, Json(request): Json<Value>) -> Response {
    let mut host = repo.lock().expect("swap fixture record");
    host.requests += 1;
    if matches!(host.directory, Directory::MoveOnDelete) {
        host.directory = Directory::Moved;
    }
    if let Some(edit) = host.concurrent_edit.take() {
        host.current = Some(edit);
    }
    if host.current.as_ref().is_some_and(|record| {
        record
            .get("cid")
            .is_some_and(|cid| Some(cid) == request.get("swapRecord"))
    }) {
        host.current = None;
    }
    host.deletes.push(request);
    drop(host);
    // Lose the response both when the swap fails and when it commits.
    StatusCode::BAD_GATEWAY.into_response()
}

async fn upload(State(repo): State<Repo>, data: bytes::Bytes) -> Response {
    let mut host = repo.lock().expect("receive portrait");
    host.requests += 1;
    if matches!(host.directory, Directory::MoveOnUpload) {
        host.directory = Directory::Moved;
    }
    drop(host);
    let cid = atproto_dasl::cid::compute_raw_cid(&data).to_string();
    let blob = json!({"$type":"blob", "ref":{"$link":cid}, "mimeType":"image/jpeg", "size":data.len()});
    ([("dpop-nonce", "fixture")], Json(json!({"blob":blob}))).into_response()
}

async fn write_record(State(repo): State<Repo>, Json(request): Json<Value>) -> Response {
    assert_eq!(request.get("repo").and_then(Value::as_str), Some(AUTHOR));
    assert_eq!(request.get("rkey").and_then(Value::as_str), Some(KEY));
    let value = request.get("record").expect("new record");
    let cid = atproto_dasl::compute_cid_from_json(value)
        .expect("compute record CID")
        .to_string();
    let mut host = repo.lock().expect("publish record");
    assert_eq!(request.get("collection").and_then(Value::as_str), Some(host.collection));
    let uri = format!("at://{AUTHOR}/{}/{KEY}", host.collection);
    host.requests += 1;
    if request.get("swapRecord") != host.current.as_ref().map(|record| &record["cid"]) {
        return StatusCode::CONFLICT.into_response();
    }
    host.current = Some(json!({"uri":uri, "cid":cid, "value":value}));
    if matches!(host.directory, Directory::MoveOnWrite) {
        host.directory = Directory::Moved;
    }
    drop(host);
    ([("dpop-nonce", "fixture")], Json(json!({"uri":uri, "cid":cid}))).into_response()
}

async fn browser(pool: PgPool, pds: &str, scope: String) -> (Router, String) {
    let files = tempfile::tempdir().expect("make key directory");
    let signing = files.path().join("signing");
    let sealing = files.path().join("sealing");
    std::fs::write(&signing, [1; 32]).expect("write signing key");
    std::fs::write(&sealing, [2; 32]).expect("write sealing key");
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("create loopback fetcher");
    let resolver: Arc<dyn IdentityResolver> = Arc::new(DidResolver::new(fetcher.clone(), pds).without_cache());
    let auth = auth::Server::new(
        pool.clone(),
        ORIGIN.into(),
        pds.into(),
        &signing,
        &sealing,
        fetcher.clone(),
        Arc::clone(&resolver),
    )
    .expect("configure test authentication");
    let grant = Grant {
        did: AUTHOR.into(),
        handle: "alice.example".into(),
        pds: pds.into(),
        issuer: pds.into(),
        token_endpoint: format!("{pds}/oauth/token"),
        revocation_endpoint: None,
        access_token: "fixture-access".into(),
        refresh_token: "fixture-refresh".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope,
        dpop_private_key: vec![3; 32],
    };
    let cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + Duration::hours(1))
        .await
        .expect("create account session");
    let client = Arc::new(Client::new(fetcher, resolver, pds, "did:web:tenor.example").expect("create World client"));
    let oauth = auth.router();
    let authenticate = auth.authenticate(Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) })));
    let router =
        api::router(Arc::new(api::State { pool, auth, client }), authenticate).expect("mount account endpoints");
    (router.merge(oauth), format!("__Host-motet_session={cookie}"))
}

async fn send(
    router: &Router,
    mut request: axum::http::request::Builder,
    actor: Option<&str>,
    body: Body,
) -> (StatusCode, Value) {
    if let Some(did) = actor {
        request = request.header("x-motet-account", did);
    }
    let response = router
        .clone()
        .oneshot(request.body(body).expect("build request"))
        .await
        .expect("route request");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4096).await.expect("read response");
    (status, serde_json::from_slice(&bytes).expect("decode response"))
}

async fn records(router: &Router, cookie: &str, actor: Option<&str>, collection: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .uri(format!(
            "/xrpc/at.motet.pilot.accountRecords?collection={collection}&cursor=next%2B%2F%3D"
        ))
        .header(header::COOKIE, cookie);
    send(router, request, actor, Body::empty()).await
}

// Even a single-account browser can have stale Settings tabs.
async fn review(router: &Router, cookie: &str, record: &Value) {
    for (actor, collection, expected) in [
        (None, POST, StatusCode::UNAUTHORIZED),
        (Some(AUTHOR), "at.motet.pilot.scene", StatusCode::BAD_REQUEST),
        (Some(AUTHOR), POST, StatusCode::OK),
    ] {
        let (status, page) = records(router, cookie, actor, collection).await;
        assert_eq!(status, expected);
        if expected == StatusCode::OK {
            assert_eq!(page, json!({"records":[record]}));
        }
    }
}

async fn remove(router: &Router, cookie: &str, actor: Option<&str>, record: &Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/xrpc/at.motet.pilot.removeAccountRecord")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json");
    let body = json!({"uri":record["uri"], "cid":record["cid"]});
    send(router, request, actor, Body::from(body.to_string())).await
}

struct Fixture {
    pool: PgPool,
    repo: Repo,
    router: Router,
    cookie: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fixture() -> Fixture {
    fixture_for(POST, format!("atproto repo:{POST}")).await
}

async fn fixture_for(collection: &'static str, scope: String) -> Fixture {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrate fixture database");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind account host");
    let origin = format!("http://{}", listener.local_addr().expect("read test address"));
    let repo = Arc::new(Mutex::new(Host {
        origin: origin.clone(),
        collection,
        current: (collection == POST).then(|| published("Original")),
        ..Host::default()
    }));
    let pds = Router::new()
        .route(&format!("/{AUTHOR}"), get(document))
        .route("/moved/{*path}", get(redirected).post(redirected))
        .route("/xrpc/com.atproto.repo.listRecords", get(list))
        .route("/xrpc/com.atproto.repo.getRecord", get(read))
        .route("/xrpc/com.atproto.repo.deleteRecord", post(delete))
        .route("/xrpc/com.atproto.repo.uploadBlob", post(upload))
        .route("/xrpc/com.atproto.repo.createRecord", post(write_record))
        .route("/xrpc/com.atproto.repo.putRecord", post(write_record))
        .with_state(Arc::clone(&repo));
    let task = tokio::spawn(async move { axum::serve(listener, pds).await.expect("serve fixture account") });
    let (router, cookie) = browser(pool.clone(), &origin, scope).await;
    Fixture {
        pool,
        repo,
        router,
        cookie,
        task,
    }
}

async fn publish_record(fixture: &Fixture, method: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::post(format!("/xrpc/at.motet.pilot.{method}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &fixture.cookie)
        .header(header::CONTENT_TYPE, "application/json");
    send(&fixture.router, request, Some(AUTHOR), Body::from(body.to_string())).await
}

fn portrait() -> String {
    let mut bytes = Vec::new();
    JpegEncoder::new(&mut bytes)
        .encode_image(&RgbImage::new(4, 6))
        .expect("encode test portrait");
    STANDARD.encode(bytes)
}

/// The former host can still accept an upload or confirm a card. Neither
/// authorizes the next step, nor may the old grant follow the account.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_move_fences_portraits_and_cards_without_losing_the_original_operation() {
    let fixture = fixture_for(CHARACTER, format!("atproto repo:{CHARACTER} blob:image/jpeg")).await;
    let host = || fixture.repo.lock().expect("inspect character host");
    let card = json!({"author":AUTHOR, "op":KEY, "name":"Sparrow", "portraitJpeg":portrait()});
    let publish = || publish_record(&fixture, "createCharacter", &card);
    for (directory, status, error) in [
        (Directory::Unavailable, StatusCode::BAD_GATEWAY, "UpstreamFailure"),
        (Directory::Ambiguous, StatusCode::BAD_GATEWAY, "UpstreamFailure"),
        (Directory::Moved, StatusCode::FORBIDDEN, "OAuthSessionRequired"),
    ] {
        host().directory = directory;
        let (code, response) = publish().await;
        assert_eq!(code, status);
        assert_eq!(response["error"], error);
    }
    assert_eq!(host().requests, 0);
    host().directory = Directory::MoveOnUpload;
    assert_eq!(publish().await.1["error"], "OAuthSessionRequired");
    assert_eq!(host().requests, 1);
    assert!(host().current.is_none());

    // A move after dispatch is not a pre-write refusal. Explicit replay
    // must find the same card, never overwrite a different one at that key.
    host().directory = Directory::MoveOnWrite;
    assert_eq!(publish().await.1["error"], "UpstreamFailure");
    let committed = host().current.clone().unwrap();
    host().directory = Directory::MoveOnRead;
    assert_eq!(publish().await.1["error"], "UpstreamFailure");
    host().directory = Directory::Current;
    let (status, replay) = publish().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["cid"], committed["cid"]);
    assert_eq!(replay["hasPortrait"], true);
    let mut changed = card;
    changed["name"] = json!("Tern");
    assert_eq!(
        publish_record(&fixture, "createCharacter", &changed).await.1["error"],
        "CharacterConflict"
    );
    assert_eq!(host().current.as_ref(), Some(&committed));
    assert_eq!(host().redirected, 0);
}

/// After an unconfirmed create, checking the card or the player's list could
/// mistake a copy on the former host for a successful publication.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_current_host_can_confirm_a_character_after_a_move() {
    let fixture = fixture_for(CHARACTER, format!("atproto repo:{CHARACTER}")).await;
    let host = || fixture.repo.lock().expect("inspect character host");
    let card = json!({"author":AUTHOR, "op":KEY, "name":"Sparrow"});
    host().directory = Directory::MoveOnWrite;
    assert_eq!(
        publish_record(&fixture, "createCharacter", &card).await.1["error"],
        "UpstreamFailure"
    );
    let lookup = |method: &str| {
        let request = Request::get(format!("/xrpc/at.motet.pilot.{method}")).header(header::COOKIE, &fixture.cookie);
        send(&fixture.router, request, None, Body::empty())
    };
    let get = format!("getCharacter?rkey={KEY}");
    for (method, during) in [
        (get.as_str(), Directory::MoveOnRead),
        ("listCharacters", Directory::MoveOnList),
    ] {
        host().directory = Directory::Moved;
        let before = host().requests;
        assert_eq!(lookup(method).await.1["error"], "OAuthSessionRequired");
        assert_eq!(host().requests, before);
        host().directory = during;
        assert_eq!(lookup(method).await.1["error"], "OAuthSessionRequired");
        assert_eq!(host().requests, before + 1);
    }
    assert_eq!(host().redirected, 0);
    host().directory = Directory::Current;
    let (status, found) = lookup(&get).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(found["cid"], host().current.as_ref().unwrap()["cid"]);
    assert_eq!(lookup("listCharacters").await.1["characters"], json!([found]));
}

/// A move can leave the old host with a different version or no card at all.
/// Neither reply should make the player abandon a pending edit as stale.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_former_host_cannot_establish_a_character_conflict_or_absence() {
    let fixture = fixture_for(CHARACTER, format!("atproto repo:{CHARACTER}")).await;
    let host = || fixture.repo.lock().expect("inspect character host");
    let card = json!({"author":AUTHOR, "op":KEY, "name":"Sparrow"});
    let (status, original) = publish_record(&fixture, "createCharacter", &card).await;
    assert_eq!(status, StatusCode::OK);
    let edit = json!({"author":AUTHOR, "rkey":KEY, "cid":original["cid"], "name":"Tern"});
    assert_eq!(
        publish_record(&fixture, "updateCharacter", &edit).await.0,
        StatusCode::OK
    );
    let revision = host().current.take().unwrap();
    for (record, outcome) in [(Some(revision), "CharacterConflict"), (None, "NotFound")] {
        host().current = record;
        host().directory = Directory::MoveOnRead;
        assert_eq!(
            publish_record(&fixture, "updateCharacter", &edit).await.1["error"],
            "OAuthSessionRequired"
        );
        host().directory = Directory::Current;
        assert_eq!(
            publish_record(&fixture, "updateCharacter", &edit).await.1["error"],
            outcome
        );
    }
    assert_eq!(host().redirected, 0);
}

/// A legacy grant allows text edits but no JPEG uploads. A move during the
/// initial read must stop both conditional replacement and deletion.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn text_edits_need_the_current_host_but_not_portrait_consent() {
    let fixture = fixture_for(CHARACTER, format!("atproto repo:{CHARACTER}")).await;
    let host = || fixture.repo.lock().expect("inspect character host");
    let card = json!({"author":AUTHOR, "op":KEY, "name":"Sparrow"});
    let (status, original) = publish_record(&fixture, "createCharacter", &card).await;
    assert_eq!(status, StatusCode::OK);
    let version = json!({"author":AUTHOR, "rkey":KEY, "cid":original["cid"]});
    let mut edit = version.clone();
    edit["name"] = json!("Tern");
    for (method, body) in [("updateCharacter", &edit), ("deleteCharacter", &version)] {
        host().directory = Directory::MoveOnRead;
        let before = host().requests;
        assert_eq!(
            publish_record(&fixture, method, body).await.1["error"],
            "OAuthSessionRequired"
        );
        assert_eq!(host().requests, before + 1);
    }
    host().directory = Directory::Current;
    let mut with_portrait = edit.clone();
    with_portrait["portraitJpeg"] = json!(portrait());
    assert_eq!(
        publish_record(&fixture, "updateCharacter", &with_portrait).await.1["error"],
        "OAuthSessionRequired"
    );
    let (status, updated) = publish_record(&fixture, "updateCharacter", &edit).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["name"], "Tern");
    assert_eq!(host().redirected, 0);
}

/// A queued retry could recreate a deleted post. A blind retry after an
/// ambiguous swap could remove a concurrent edit. Neither is acceptable.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_pinned_author_can_remove_a_settled_version_and_confirm_absence() {
    let Fixture {
        pool,
        repo,
        router,
        cookie,
        ..
    } = &fixture().await;
    let original = published("Original");
    repo.lock().expect("schedule concurrent edit").concurrent_edit = Some(published("Revision"));
    review(router, cookie, &original).await;
    for actor in [None, Some("did:web:other.example")] {
        assert_eq!(
            remove(router, cookie, actor, &original).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    for uri in [
        format!("at://did:web:other.example/{POST}/{KEY}"),
        format!("at://{AUTHOR}/at.motet.pilot.scene/{KEY}"),
    ] {
        let foreign = json!({"uri":uri, "cid":original["cid"]});
        assert_eq!(
            remove(router, cookie, Some(AUTHOR), &foreign).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let pending = json!({"stage":"publishing", "rkey":KEY, "record":original["value"]});
    let id = outbox::enqueue(pool, AUTHOR, KEY, "create-post", &pending)
        .await
        .expect("enqueue unfinished post");
    let attempt = || remove(router, cookie, Some(AUTHOR), &original);
    assert_eq!(attempt().await.1["error"], "RecordPending");
    assert_eq!(
        repo.lock().expect("check for premature deletes").deletes,
        Vec::<Value>::new()
    );
    sqlx::query("UPDATE service.outbox SET state = 'failed' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .expect("settle outbox attempt");
    for _ in 0..2 {
        let (status, conflict) = attempt().await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflict["error"], "RecordConflict");
    }
    let revision = published("Revision");
    assert_eq!(
        repo.lock().expect("check edited record").current.as_ref(),
        Some(&revision)
    );
    let expected = json!({"uri":revision["uri"], "cid":revision["cid"]});
    for _ in 0..2 {
        let (status, receipt) = remove(router, cookie, Some(AUTHOR), &revision).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt, expected);
    }
    let swap = |record: &Value| json!({"repo":AUTHOR, "collection":POST, "rkey":KEY, "swapRecord":record["cid"]});
    let host = repo.lock().expect("inspect deletion history");
    assert_eq!(host.deletes, [swap(&original), swap(&revision)]);
    assert!(host.current.is_none());
    drop(host);
}

/// Even immediately after a valid review, neither a stale grant nor a
/// directory outage authorizes using the old host or forwarding its grant.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_current_unambiguous_host_can_list_or_remove_records() {
    let Fixture {
        repo, router, cookie, ..
    } = &fixture().await;
    let original = published("Original");
    review(router, cookie, &original).await;
    let requests = repo.lock().expect("read request count").requests;
    for (directory, status, error) in [
        (Directory::Unavailable, StatusCode::BAD_GATEWAY, "UpstreamFailure"),
        (Directory::Ambiguous, StatusCode::BAD_GATEWAY, "UpstreamFailure"),
        (Directory::Moved, StatusCode::FORBIDDEN, "OAuthSessionRequired"),
    ] {
        repo.lock().expect("change directory result").directory = directory;
        for (code, body) in [
            records(router, cookie, Some(AUTHOR), POST).await,
            remove(router, cookie, Some(AUTHOR), &original).await,
        ] {
            assert_eq!(code, status);
            assert_eq!(body["error"], error);
        }
    }
    let host = repo.lock().expect("inspect host calls");
    assert_eq!(host.requests, requests);
    assert_eq!(host.redirected, 0);
}

async fn switch(router: &Router, cookie: &str, from: &str, to: &str) -> String {
    let request = Request::post("/oauth/switch")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, cookie)
        .header("x-motet-account", from)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("did={to}")))
        .expect("build switch request");
    let response = router.clone().oneshot(request).await.expect("switch accounts");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    response.headers()[header::SET_COOKIE]
        .to_str()
        .expect("switch returns an ASCII session cookie")
        .split_once(';')
        .expect("session cookie precedes its attributes")
        .0
        .to_owned()
}

/// The saved session ID survives a switch. A slow host lookup must not let
/// the old tab borrow that session to export a page or delete a post.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn switching_during_host_resolution_fences_the_old_settings_tab() {
    const BOB: &str = "did:web:bob.example";
    let Fixture {
        pool,
        repo,
        router,
        cookie,
        ..
    } = &fixture().await;
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let (_, alice) = cookie.split_once('=').unwrap();
    let mut other = store.get_session::<Grant>(alice).await.unwrap().unwrap().grant;
    other.did = BOB.into();
    other.handle = "bob.example".into();
    let bob = store
        .create_session(&other, Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    let pair = format!("{alice}.{bob}.initial");
    let binding: [u8; 32] = Sha256::digest(pair.as_bytes()).into();
    sqlx::query("UPDATE service.oauth_sessions SET browser_binding = $1")
        .bind(binding.as_slice())
        .execute(pool)
        .await
        .expect("save both accounts in one browser");
    let mut selected = format!("__Host-motet_session={pair}");
    let original = published("Original");
    for deleting in [true, false] {
        let (reached, waiting) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        repo.lock().expect("pause host lookup").pause = Some((reached, resume));
        let request = async {
            if deleting {
                remove(router, &selected, Some(AUTHOR), &original).await
            } else {
                records(router, &selected, Some(AUTHOR), POST).await
            }
        };
        let change = async {
            tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
                .await
                .expect("request reaches directory")
                .unwrap();
            let next = switch(router, &selected, AUTHOR, BOB).await;
            release.send(()).expect("finish host lookup");
            next
        };
        let ((status, body), next) = tokio::join!(request, change);
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "OAuthSessionRequired");
        selected = switch(router, &next, BOB, AUTHOR).await;
    }
    assert_eq!(repo.lock().expect("count stale PDS calls").requests, 0);
    review(router, &selected, &original).await;
}

/// If the account moves during a request, the old repo's answer no longer
/// permits releasing a page, sending a swap, or confirming absence.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_move_during_review_or_deletion_invalidates_the_old_hosts_answer() {
    let Fixture {
        repo, router, cookie, ..
    } = &fixture().await;
    let original = published("Original");
    let attempt = || remove(router, cookie, Some(AUTHOR), &original);
    repo.lock().expect("move account on list").directory = Directory::MoveOnList;
    assert_eq!(
        records(router, cookie, Some(AUTHOR), POST).await.1["error"],
        "OAuthSessionRequired"
    );
    repo.lock().expect("move account on read").directory = Directory::MoveOnRead;
    assert_eq!(attempt().await.1["error"], "OAuthSessionRequired");
    assert_eq!(
        repo.lock().expect("check for premature deletes").deletes,
        Vec::<Value>::new()
    );
    for directory in [Directory::MoveOnDelete, Directory::MoveOnAbsence] {
        {
            let mut host = repo.lock().expect("set move boundary");
            host.directory = directory;
            host.current = Some(original.clone());
        }
        assert_eq!(attempt().await.1["error"], "OAuthSessionRequired");
        assert!(repo.lock().expect("check deleted record").current.is_none());
    }
    repo.lock().expect("move account on absence").directory = Directory::MoveOnRead;
    assert_eq!(attempt().await.1["error"], "OAuthSessionRequired");
    assert_eq!(repo.lock().expect("count redirected calls").redirected, 0);
}

/// An author's repo can still publish earlier prose. A missing admission
/// must neither bypass a World cutoff nor hide other unadmitted posts.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_read_cutoff_filters_the_host_page_without_losing_public_posts_or_the_cursor() {
    let Fixture {
        pool,
        repo,
        router,
        cookie,
        ..
    } = &fixture().await;
    let read = || records(router, cookie, Some(AUTHOR), POST);
    let original = published("Original");
    let other = post_at("3jzfcijpj2z2b", "did:web:public.example", "Still public");
    let unknown = post_at("3jzfcijpj2z2c", "", "No valid World");
    repo.lock().expect("set up mixed record page").page =
        Some(json!({"records":[original, other, unknown], "cursor":"later"}));
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started) VALUES ('did:web:world.example', '{}')")
        .execute(pool)
        .await
        .expect("start World cutoff");
    assert_eq!(read().await.1, json!({"records":[original, other], "cursor":"later"}));
    sqlx::query("UPDATE service.public_post_cutoff SET reads_restricted = true WHERE world = 'did:web:world.example'")
        .execute(pool)
        .await
        .expect("restrict public reads");
    assert_eq!(read().await.1, json!({"records":[other], "cursor":"later"}));
    repo.lock().expect("set up hidden post page").page = Some(json!({"records":[original], "cursor":"later"}));
    assert_eq!(read().await.1, json!({"records":[], "cursor":"later"}));
}

/// A saved theme must survive a lost reply without a duplicate, and an old tab
/// must not overwrite a newer version. Without its own permission check, an
/// older session would report a broken account host instead of offering renewal.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_saved_theme_replays_exactly_and_never_overwrites_a_newer_version() {
    let old = fixture_for(THEME, format!("atproto repo:{CHARACTER}")).await;
    let theme = json!({"rkey":KEY, "name":"Winter", "theme":{"preset":"vellum", "primary":"#335577"}});
    let (status, refused) = publish_record(&old, "saveTheme", &theme).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["error"], "OAuthSessionRequired");
    assert_eq!(old.repo.lock().expect("inspect old session").requests, 0);

    let fixture = fixture_for(THEME, format!("atproto repo:{THEME}")).await;
    let host = || fixture.repo.lock().expect("inspect theme host");
    let save = |body: Value| {
        let fixture = &fixture;
        async move { publish_record(fixture, "saveTheme", &body).await }
    };
    let edit = |key: &str, value: Value| {
        let mut body = theme.clone();
        body[key] = value;
        body
    };
    let invalid = edit("theme", json!({"preset":"vellum", "primary":"url(external)"}));
    assert_eq!(save(invalid).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(host().requests, 0);

    let (status, first) = save(theme.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(save(theme.clone()).await, (StatusCode::OK, first.clone()));
    let another = edit("name", json!("Summer"));
    assert_eq!(save(another).await.1["error"], "RecordConflict");

    let created = host().current.clone().expect("saved theme")["value"]["createdAt"].clone();
    let mut renamed = edit("name", json!("Deep winter"));
    renamed["cid"] = first["cid"].clone();
    let (status, second) = save(renamed.clone()).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_ne!(second["cid"], first["cid"]);
    assert_eq!(save(renamed).await, (StatusCode::OK, second.clone()));
    let mut stale = edit("name", json!("Old tab"));
    stale["cid"] = first["cid"].clone();
    assert_eq!(save(stale).await.1["error"], "RecordConflict");
    let current = host().current.clone().expect("current theme");
    assert_eq!(current["cid"], second["cid"]);
    assert_eq!(current["value"]["name"], "Deep winter");
    assert_eq!(current["value"]["createdAt"], created);

    let (status, _) = remove(&fixture.router, &fixture.cookie, Some(AUTHOR), &current).await;
    assert_eq!(status, StatusCode::OK);
    assert!(host().current.is_none());
}
