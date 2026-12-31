//! Scene controls preserve authorization, admission and archive-derived public reads.
//!
//! The author's PDS is a small HTTP fixture which stores the actual record and
//! signs service tokens. AppView authentication, tenor authorization, rules,
//! publication, archive and public reads use their production implementations.
//! The account-switch test also holds a fixture World reply at the HTTP boundary.

#[path = "scene_controls/campaign.rs"]
mod campaign;
#[path = "scene_controls/creation.rs"]
mod creation;
#[path = "scene_controls/delegate.rs"]
mod delegate;
#[path = "scene_controls/membership.rs"]
mod membership;
#[path = "scene_controls/release.rs"]
mod release;
#[path = "scene_controls/relocation.rs"]
mod relocation;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint, verify};
use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{Duration as ChronoDuration, Utc};
use motet_appview::api;
use motet_appview::archive::Archive;
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::SessionStore;
use motet_appview::event::{Action, Event, RecordEvent};
use motet_appview::indexer::Indexer;
use motet_appview::{MIGRATOR, auth, projection, writes};
use motet_net::{Fetcher, Policy};
use motet_rules::world::Command;
use motet_rules::{Did, OperationId, SceneId};
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::publication::PublicationError;
use motet_tenor::repo::{self, Write};
use motet_tenor::shard::{Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::{self, ProfileInput, SpaceWrite};
use motet_tenor::store::keys;
use motet_tenor::world::{Status, WorldInfo};
use object_store::memory::InMemory;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::{Mutex, Notify};
use tower::ServiceExt as _;

const APPVIEW_DID: &str = "did:web:motet.example";
const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const OWNER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const AUTHOR: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const ORIGIN: &str = "https://motet.example";
const SCENE: &str = "room";
const SCENE_COLLECTION: &str = "at.motet.pilot.scene";
const POST_COLLECTION: &str = "at.motet.pilot.post";
const SUBMIT: &str = "at.motet.pilot.play.submitAdmission";
const MEMBERSHIP: &str = "at.motet.pilot.play.membership";
const DIRECTORY: &str = "at.motet.pilot.play.listMemberWorlds";
const CONTROLS: &str = "at.motet.pilot.play.getSceneControls";
const LEGACY_SCOPE: &str = concat!(
    "atproto repo:at.motet.pilot.post repo:at.motet.pilot.profile repo:at.motet.pilot.character ",
    "rpc:at.motet.pilot.tenor.reserveWorld?aud=* rpc:at.motet.pilot.tenor.createWorld?aud=* ",
    "rpc:at.motet.pilot.play.openScene?aud=* rpc:at.motet.pilot.play.setSceneCast?aud=* ",
    "rpc:at.motet.pilot.play.closeScene?aud=* rpc:at.motet.pilot.play.submitAdmission?aud=*"
);

fn document(did: &str, key: &KeyData, services: &Value) -> Document {
    let public = to_public(key).expect("fixture key has a public component").to_string();
    serde_json::from_value(json!({
        "id": did,
        "verificationMethod": [{"id": format!("{did}#atproto"), "type": "Multikey", "controller": did,
            "publicKeyMultibase": public.strip_prefix("did:key:").expect("public key is multibase")}],
        "service": services,
    }))
    .expect("fixture DID document")
}

#[derive(Clone)]
struct WrittenPost {
    uri: String,
    cid: String,
    value: Value,
}

struct AuthorPds {
    key: KeyData,
    posts: Mutex<BTreeMap<String, WrittenPost>>,
    created: Hold,
    refreshes: AtomicUsize,
}

#[derive(Deserialize)]
struct CreateRecord {
    repo: String,
    collection: String,
    rkey: String,
    record: Value,
}

fn nonce_response(value: Value) -> Response {
    let mut response = Json(value).into_response();
    response
        .headers_mut()
        .insert("dpop-nonce", HeaderValue::from_static("pds-nonce"));
    response
}

fn assert_dpop(headers: &HeaderMap) {
    assert!(headers.get("dpop").is_some(), "the PDS receives a DPoP proof");
    assert!(
        headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("DPoP "))
    );
}

async fn create_record(
    State(pds): State<Arc<AuthorPds>>,
    headers: HeaderMap,
    Json(input): Json<CreateRecord>,
) -> Response {
    assert_dpop(&headers);
    assert_eq!(input.repo, AUTHOR);
    assert_eq!(input.collection, POST_COLLECTION);
    let bytes = atproto_dasl::to_vec_from_json(&input.record).expect("post encodes as DRISL");
    let cid = atproto_dasl::cid::compute_cid(&bytes).to_string();
    let uri = format!("at://{AUTHOR}/{POST_COLLECTION}/{}", input.rkey);
    let written = WrittenPost {
        uri: uri.clone(),
        cid: cid.clone(),
        value: input.record,
    };
    assert!(
        pds.posts.lock().await.insert(input.rkey, written).is_none(),
        "post creates only once"
    );
    pds.created.pause().await;
    nonce_response(json!({"uri": uri, "cid": cid}))
}

async fn get_record(State(pds): State<Arc<AuthorPds>>, Query(query): Query<BTreeMap<String, String>>) -> Response {
    assert_eq!(query.get("repo").map(String::as_str), Some(AUTHOR));
    assert_eq!(query.get("collection").map(String::as_str), Some(POST_COLLECTION));
    let posts = pds.posts.lock().await;
    let Some(record) = query.get("rkey").and_then(|key| posts.get(key)) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"RecordNotFound"}))).into_response();
    };
    Json(json!({"uri": record.uri, "cid": record.cid, "value": record.value})).into_response()
}

async fn service_token(
    State(pds): State<Arc<AuthorPds>>,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    assert_dpop(&headers);
    let method = query.get("lxm").expect("a service token names its method");
    let audience = if matches!(method.as_str(), DIRECTORY | creation::RESERVE | creation::CREATE) {
        "did:web:tenor.example".to_owned()
    } else {
        format!("{WORLD}#motet_tenor")
    };
    assert_eq!(query.get("aud"), Some(&audience));
    assert!(
        [
            SUBMIT,
            MEMBERSHIP,
            DIRECTORY,
            creation::RESERVE,
            creation::CREATE,
            "at.motet.pilot.play.memberOverview",
            "at.motet.pilot.play.openMembersScene",
            "at.motet.pilot.play.manageWorld",
            "at.motet.pilot.play.applications",
            "at.motet.pilot.play.campaign",
            "at.motet.pilot.play.deleteWorld",
            "at.motet.pilot.play.openScene",
            "at.motet.pilot.play.setSceneCast",
            "at.motet.pilot.play.closeScene",
            CONTROLS,
        ]
        .contains(&method.as_str())
    );
    let authorization = headers
        .get(header::AUTHORIZATION)
        .expect("PDS request carries authorization")
        .to_str()
        .expect("authorization is text");
    let access = authorization.strip_prefix("DPoP ").expect("authenticated PDS request");
    if (access == "legacy-author" && method == CONTROLS)
        || (access == "narrowed-owner" && matches!(method.as_str(), MEMBERSHIP | CONTROLS))
    {
        let mut response = (StatusCode::FORBIDDEN, Json(json!({"error":"InsufficientScope"}))).into_response();
        response
            .headers_mut()
            .insert("dpop-nonce", HeaderValue::from_static("pds-nonce"));
        return response;
    }
    let actor = if access == "legacy-author" { AUTHOR } else { access };
    assert!(
        [OWNER, AUTHOR].contains(&actor),
        "the access token identifies a fixture account"
    );
    nonce_response(json!({"token": sign_token(&pds.key, actor, audience, method)}))
}

fn sign_token(key: &KeyData, actor: &str, audience: String, method: &str) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    let mut claims = Claims::new(JoseClaims {
        issuer: Some(actor.into()),
        audience: Some(audience),
        json_web_token_id: Some(uuid::Uuid::now_v7().to_string()),
        issued_at: Some(now),
        expiration: Some(now + 60),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), method.into());
    let header = Header::try_from(key.clone()).expect("author key has a JWT algorithm");
    mint(key, &header, &claims).expect("author PDS signs service token")
}

struct Directory(BTreeMap<String, Document>);

#[async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, subject: &str) -> anyhow::Result<Document> {
        self.0
            .get(subject)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown DID"))
    }
}

struct SceneFact {
    document: Document,
    rev: String,
    cid: String,
    value: Value,
}

struct Initialize {
    tenor_endpoint: String,
}

impl Op for Initialize {
    type Output = SceneFact;
    type Error = PublicationError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<SceneFact, PublicationError> {
        let world = Did::new(WORLD);
        txn.begin_world(world.clone(), 1).expect("fresh World");
        let signing = txn.generate_key(&world, Purpose::Signing).expect("World signing key");
        txn.generate_key(&world, Purpose::Kem).expect("World KEM key");
        let document = document(
            WORLD,
            &signing,
            &json!([
                {"id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":self.tenor_endpoint}
            ]),
        );
        let info = WorldInfo {
            did: world.clone(),
            owner: Did::new(OWNER),
            handle: "scene.motet.test".into(),
            epoch: 1,
            status: Status::Active,
            created: atproto_record::datetime::Datetime::now().into_string(),
            document: document.clone(),
        };
        txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
        repo::genesis(txn, &world).await?;
        spaces::bootstrap(
            txn,
            &world,
            &Did::new(OWNER),
            ProfileInput {
                public: true,
                ..ProfileInput::default()
            },
        )
        .await?;
        let members = spaces::world_space(&world, spaces::MEMBERS)?;
        spaces::write_as_world(
            txn,
            &members,
            vec![
                SpaceWrite::create("group.opensocial.role", "player", &json!({"displayName":"Player"}))?,
                SpaceWrite::create(
                    "group.opensocial.membership",
                    AUTHOR,
                    &json!({
                        "member": AUTHOR, "roles":["player"], "createdAt":"2026-10-26T00:00:00Z"
                    }),
                )?,
            ],
        )
        .await?;
        let scene = json!({"$type": SCENE_COLLECTION, "title":"The cast-only scene", "state":"open",
            "cast":[OWNER, AUTHOR], "openedBy":OWNER, "createdAt":"2026-10-26T00:00:00Z"});
        let committed = repo::commit(
            txn,
            &world,
            vec![Write::Create {
                collection: SCENE_COLLECTION.parse().expect("valid scene collection"),
                rkey: SCENE.into(),
                record: repo::record_from_json(&scene).expect("scene encodes"),
            }],
            None,
        )
        .await?;
        let cid = committed
            .results
            .first()
            .and_then(|(_, cid)| *cid)
            .expect("scene was written")
            .to_string();
        txn.command(
            world,
            OperationId::new("open-scene"),
            Command::OpenScene {
                scene: SceneId::new(SCENE),
                cast: BTreeSet::from([Did::new(OWNER), Did::new(AUTHOR)]),
            },
        )
        .await?
        .expect("scene opens");
        Ok(SceneFact {
            document,
            rev: committed.rev.to_string(),
            cid,
            value: scene,
        })
    }
}

async fn json_response(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("bounded response");
    (status, serde_json::from_slice(&body).expect("JSON response"))
}

#[derive(Clone, Copy)]
enum HostReply {
    Current,
    Legacy,
    Disabled,
    HideReceipt,
}

// Change only the HTTP reply. Authorization, publication and replay still run
// on the real tenor, including when a conflict replaces a committed receipt.
async fn host_reply(
    State(mode): State<Arc<Mutex<HostReply>>>,
    request: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    let mode = *mode.lock().await;
    let controls = request.uri().path() == "/xrpc/at.motet.pilot.play.getSceneControls";
    let open = request.uri().path() == "/xrpc/at.motet.pilot.play.openScene";
    let cast = request.uri().path() == "/xrpc/at.motet.pilot.play.setSceneCast";
    let response = next.run(request).await;
    if !response.status().is_success() {
        return response;
    }
    match mode {
        HostReply::Legacy | HostReply::Disabled if controls => {
            let (_, mut reply) = json_response(response).await;
            let fields = reply.as_object_mut().expect("scene controls object");
            if matches!(mode, HostReply::Legacy) {
                fields.remove("orderedTurns");
                fields.remove("characterCast");
                fields.remove("moveScene");
            } else {
                fields.insert("orderedTurns".into(), json!(false));
                fields.insert("characterCast".into(), json!(false));
                fields.insert("moveScene".into(), json!(false));
            }
            Json(reply).into_response()
        }
        HostReply::HideReceipt if cast => {
            (StatusCode::CONFLICT, Json(json!({"error":"SceneMoveUnavailable"}))).into_response()
        }
        HostReply::HideReceipt if open => {
            (StatusCode::CONFLICT, Json(json!({"error":"OrderedTurnsUnavailable"}))).into_response()
        }
        _ => response,
    }
}

fn test_auth(
    pool: &sqlx::PgPool,
    pds_url: &str,
    fetcher: &Fetcher,
    resolver: &Arc<dyn IdentityResolver>,
) -> Arc<auth::Server> {
    let keys_dir = tempfile::tempdir().expect("temporary OAuth key directory");
    let signing = keys_dir.path().join("signing");
    let sealing = keys_dir.path().join("sealing");
    std::fs::write(&signing, [1; 32]).expect("write the signing key");
    std::fs::write(&sealing, [2; 32]).expect("write the sealing key");
    auth::Server::new(
        pool.clone(),
        ORIGIN.into(),
        pds_url.into(),
        &signing,
        &sealing,
        fetcher.clone(),
        Arc::clone(resolver),
    )
    .expect("construct the OAuth server")
}

fn author_grant(pds_url: &str) -> Grant {
    Grant {
        did: AUTHOR.into(),
        handle: "author.motet.test".into(),
        pds: pds_url.into(),
        issuer: pds_url.into(),
        token_endpoint: format!("{pds_url}/oauth/token"),
        revocation_endpoint: None,
        access_token: AUTHOR.into(),
        refresh_token: "test-refresh-token".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope: auth::login::SCOPE.into(),
        dpop_private_key: vec![3; 32],
    }
}

// Pause a successful token, PDS or World reply while permissions change.
// Waiting for the request, not the clock, orders the race.
#[derive(Default)]
struct Hold {
    ready: Notify,
    resume: Notify,
    armed: AtomicBool,
}

impl Hold {
    async fn pause(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.ready.notify_one();
            self.resume.notified().await;
        }
    }

    async fn during<T>(&self, request: impl Future<Output = T>, change: impl Future<Output = ()>) -> T {
        self.both(request, change).await.0
    }

    async fn wait(&self, request: impl Future) {
        self.armed.store(true, Ordering::SeqCst);
        tokio::select! {
            () = self.ready.notified() => (),
            _ = request => panic!("the request ended before reaching the held response"),
        }
    }

    async fn both<T, U>(&self, request: impl Future<Output = T>, change: impl Future<Output = U>) -> (T, U) {
        tokio::pin!(request);
        self.wait(&mut request).await;
        let receipt = change.await;
        self.resume.notify_one();
        (request.await, receipt)
    }
}

#[derive(Default)]
struct Delays {
    token: Hold,
    world: Hold,
    controls_token: Hold,
    controls: Hold,
    queries: AtomicUsize,
    posts: AtomicUsize,
}

async fn delay_reply(
    State(delays): State<Arc<Delays>>,
    request: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    let procedure = request.method() == axum::http::Method::POST;
    let hold = if procedure {
        delays.posts.fetch_add(1, Ordering::SeqCst);
        &delays.world
    } else if request.uri().path() == "/xrpc/at.motet.pilot.play.getSceneControls" {
        delays.queries.fetch_add(1, Ordering::SeqCst);
        &delays.controls
    } else if request.uri().query().is_some_and(|params| params.contains(CONTROLS)) {
        &delays.controls_token
    } else {
        &delays.token
    };
    let reply = next.run(request).await;
    if reply.status().is_success() {
        hold.pause().await;
    }
    reply
}

fn accepted() -> Json<Value> {
    Json(json!({
        "world": WORLD, "revision":"current", "closed":true, "member":true, "joinPolicy":"invite",
        "details":{"displayName":"The watch","joinPolicy":"invite"}, "draft":{"name":"Tern"},
        "applications":[{"member":AUTHOR,"version":"3jzfcijpj2z2b","revision":"old",
            "status":"accepted","updatedAt":"2026-01-02T03:04:05Z"}]
    }))
}

async fn switch_account(app: &axum::Router, cookie: &str) {
    let request = Request::post("/oauth/switch")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, format!("__Host-motet_session={cookie}"))
        .header("X-Motet-Account", AUTHOR)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("did={OWNER}")))
        .expect("build the switch request");
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .expect("route the switch request")
            .status(),
        StatusCode::NO_CONTENT
    );
}

fn delegated_procedure(key: &KeyData, method: &str, body: &Value) -> Request<Body> {
    let nsid = format!("at.motet.pilot.{method}");
    let token = sign_token(key, AUTHOR, APPVIEW_DID.into(), &nsid);
    Request::post(format!("/xrpc/{nsid}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build the delegated procedure request")
}

async fn single_account(store: &SessionStore, endpoint: &str) -> String {
    store
        .create_session(&author_grant(endpoint), Utc::now() + ChronoDuration::hours(1))
        .await
        .expect("create the author session")
}

async fn narrow_rpc(store: &SessionStore, author: &str, method: &str) {
    let session = store
        .get_session::<Grant>(author)
        .await
        .expect("read the author session")
        .expect("the author is signed in before narrowing the grant");
    store
        .refresh(author, session.generation, |mut grant: Grant| async move {
            grant.scope = grant.scope.replace(
                &format!("rpc:{method}?aud=*"),
                &format!("rpc:{method}?aud=did:web:another.test%23motet_tenor"),
            );
            Ok::<_, ()>(grant)
        })
        .await
        .expect("narrow the author's RPC grant")
        .expect("the author still has a session");
}

async fn pair(pool: &sqlx::PgPool, store: &SessionStore, endpoint: &str) -> String {
    let mut grant = author_grant(endpoint);
    let expires = Utc::now() + ChronoDuration::hours(1);
    let author = store
        .create_session(&grant, expires)
        .await
        .expect("create the author session");
    grant.did = OWNER.into();
    grant.handle = "owner.motet.test".into();
    grant.access_token = OWNER.into();
    let owner = store
        .create_session(&grant, expires)
        .await
        .expect("create the owner session");
    let cookie = format!("{author}.{owner}.initial");
    let binding: [u8; 32] = Sha256::digest(cookie.as_bytes()).into();
    sqlx::query("UPDATE service.oauth_sessions SET browser_binding = $1 WHERE browser_binding IS NULL")
        .bind(binding.as_slice())
        .execute(pool)
        .await
        .expect("bind both sessions to the test browser");
    cookie
}

async fn delayed_world(
    pool: &sqlx::PgPool,
    delays: &Arc<Delays>,
) -> (axum::Router, String, tokio::task::JoinHandle<()>) {
    let key = generate_key(KeyType::K256Private).expect("generate the test signing key");
    delayed_world_with_key(pool, delays, key).await
}

async fn delayed_world_with_key(
    pool: &sqlx::PgPool,
    delays: &Arc<Delays>,
    key: KeyData,
) -> (axum::Router, String, tokio::task::JoinHandle<()>) {
    delayed_world_with_router(pool, delays, key, |state, authenticate| {
        let oauth = state.auth.router();
        api::router(state, authenticate)
            .expect("register the test RPCs")
            .merge(oauth)
    })
    .await
}

async fn delayed_world_with_router(
    pool: &sqlx::PgPool,
    delays: &Arc<Delays>,
    key: KeyData,
    router: impl FnOnce(Arc<api::State>, motet_xrpc::server::Authenticate) -> axum::Router,
) -> (axum::Router, String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the World fixture");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("read the World fixture address")
    );
    let world = document(
        WORLD,
        &key,
        &json!([
            {"id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":endpoint}
        ]),
    );
    let resolver: Arc<dyn IdentityResolver> = Arc::new(Directory(BTreeMap::from([
        (WORLD.into(), world),
        (AUTHOR.into(), document(AUTHOR, &key, &json!([]))),
    ])));
    let receipt = || async {
        Json(json!({
            "scene": SCENE, "uri": format!("at://{WORLD}/{SCENE_COLLECTION}/{SCENE}"),
            "cid": atproto_dasl::cid::compute_cid(b"scene").to_string()
        }))
    };
    let host = axum::Router::new()
        .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
        .route(
            "/xrpc/at.motet.pilot.tenor.reserveWorld",
            post(|Json(input)| async move { creation::reserve(&input) }),
        )
        .route(
            "/xrpc/at.motet.pilot.tenor.createWorld",
            post(|Json(input)| async move { creation::create(&input) }),
        )
        .route("/xrpc/at.motet.pilot.play.applications", post(|| async { accepted() }))
        .route(
            "/xrpc/at.motet.pilot.play.membership",
            post(|| async { membership::roster() }),
        )
        .route(
            "/xrpc/at.motet.pilot.play.listMemberWorlds",
            post(|| async { membership::directory() }),
        )
        .route(
            "/xrpc/at.motet.pilot.play.campaign",
            post(|| async { campaign::journal() }),
        )
        .route("/xrpc/at.motet.pilot.play.openScene", post(receipt))
        .route("/xrpc/at.motet.pilot.play.setSceneCast", post(receipt))
        .route(
            "/xrpc/at.motet.pilot.play.getSceneControls",
            get(|| async {
                Json(json!({"setCast":true,"close":true,"characterCast":true,"orderedTurns":true,"moveScene":true}))
            }),
        )
        .with_state(Arc::new(AuthorPds {
            key,
            posts: Mutex::new(BTreeMap::new()),
            created: Hold::default(),
            refreshes: AtomicUsize::new(0),
        }))
        .layer(axum::middleware::from_fn_with_state(Arc::clone(delays), delay_reply));
    let task = tokio::spawn(async move { axum::serve(listener, host).await.expect("serve the delayed World") });
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("construct the local fetcher");
    let auth = test_auth(pool, &endpoint, &fetcher, &resolver);
    let client = Arc::new(
        writes::client::Client::new(fetcher, Arc::clone(&resolver), &endpoint, "did:web:tenor.example")
            .expect("construct the World client"),
    );
    let fallback = motet_xrpc::service_auth::authenticate(resolver, Arc::new(|aud| aud == APPVIEW_DID));
    let authenticate = auth.authenticate(fallback);
    let state = api::State {
        pool: pool.clone(),
        auth,
        client,
    };
    let app = router(Arc::new(state), authenticate);
    (app, endpoint, task)
}

/// The saved session is still live after switching accounts. Checking just
/// its ID would forward stale writes or release a previous player's draft.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn switching_accounts_blocks_delayed_scene_writes_and_application_drafts() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let role = format!("at://{AUTHOR}/at.motet.pilot.character/3jzfcijpj2z2a");
    let cid = atproto_dasl::cid::compute_cid(b"scene").to_string();
    for (method, input) in [
        (
            "openScene",
            json!({"world":WORLD,"op":"open","title":"Watch","cast":[AUTHOR],"characters":[role]}),
        ),
        (
            "openScene",
            json!({"world":WORLD,"op":"turns","title":"Watch","turnDays":7}),
        ),
        (
            "setSceneCast",
            json!({"world":WORLD,"op":"cast","scene":SCENE,"swapRecord":cid,"cast":[AUTHOR],"characters":[role]}),
        ),
        (
            "setSceneCast",
            json!({"world":WORLD,"op":"move","scene":SCENE,"swapRecord":cid,"cast":[AUTHOR],"moveTo":{"arc":""}}),
        ),
        (
            "applications",
            json!({"actor":AUTHOR,"world":WORLD,"action":"discardDraft","version":"3jzfcijpj2z2b","op":"discard"}),
        ),
    ] {
        let cookie = pair(&pool, &store, &endpoint).await;
        let request = procedure(&app, &cookie, method, &input);
        let (status, reply) = delays.token.during(request, switch_account(&app, &cookie)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method}: {reply}");
        assert_eq!(delays.posts.load(Ordering::SeqCst), 0, "{method} reached the World");
    }
    // A switch after dispatch must hide the receipt without suggesting
    // that it is safe to open a second scene with a new operation ID.
    let input = json!({"world":WORLD,"op":"late","title":"Watch","turnDays":7});
    let cookie = pair(&pool, &store, &endpoint).await;
    let request = procedure(&app, &cookie, "openScene", &input);
    let (status, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(!reply.to_string().contains(SCENE));

    let input = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    let cookie = pair(&pool, &store, &endpoint).await;
    let current = successful_procedure(&app, &cookie, "applications", &input).await;
    assert_eq!(current.pointer("/draft/name"), Some(&json!("Tern")));
    let request = procedure(&app, &cookie, "applications", &input);
    let (status, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!reply.to_string().contains("Tern"));
    // A provider can remove the application grant on refresh without any switch.
    let cookie = pair(&pool, &store, &endpoint).await;
    let (author, _) = cookie.split_once('.').unwrap();
    let request = procedure(&app, &cookie, "applications", &input);
    let narrow = async {
        let session = store.get_session::<Grant>(author).await.unwrap().unwrap();
        let renewed = store
            .refresh(author, session.generation, |mut grant: Grant| async move {
                grant.scope = LEGACY_SCOPE.into();
                Ok::<_, ()>(grant)
            })
            .await
            .unwrap();
        assert!(renewed.is_some());
    };
    let (status, reply) = delays.world.during(request, Box::pin(narrow)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(reply["error"], "OAuthSessionRequired");
    assert!(!reply.to_string().contains("Tern"));

    let cookie = pair(&pool, &store, &endpoint).await;
    let (author, _) = cookie.split_once('.').unwrap();
    let request = procedure(&app, &cookie, "applications", &input);
    let (status, reply) = delays
        .world
        .during(
            request,
            Box::pin(async {
                store.revoke(author).await.unwrap();
            }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!reply.to_string().contains("Tern"));
    task.abort();
}

/// Current authority governs scene changes and admission, even when retries carry an old swap.
/// Catches trusted body actors, repo-only cast/close writes, and retries checked after CAS.
/// Checking only at admission would publish fresh posts after removal or closure.
/// Legacy grants can refresh and post without optional discovery; requiring its scope globally would revoke them.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
#[expect(
    clippy::too_many_lines,
    reason = "one ordered journey shares the authenticated tenor and isolated archive"
)]
async fn scene_controls_refuse_unauthorized_actors_and_removed_or_closed_admissions() {
    let author_key = generate_key(KeyType::K256Private).expect("author signing key");
    let pds = Arc::new(AuthorPds {
        key: author_key.clone(),
        posts: Mutex::new(BTreeMap::new()),
        created: Hold::default(),
        refreshes: AtomicUsize::new(0),
    });
    let pds_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pds_url = format!("http://{}", pds_listener.local_addr().unwrap());
    let pds_router = axum::Router::new()
        .route("/oauth/token", post(refresh))
        .route("/xrpc/com.atproto.repo.createRecord", post(create_record))
        .route("/xrpc/com.atproto.repo.getRecord", get(get_record))
        .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
        .with_state(Arc::clone(&pds));
    let pds_task = tokio::spawn(async move { axum::serve(pds_listener, pds_router).await.unwrap() });

    let tenor_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tenor_url = format!("http://{}", tenor_listener.local_addr().unwrap());
    let shard = Shard::open(
        Arc::new(InMemory::new()),
        "scene-controls",
        Arc::new(MasterKey::from_bytes(&[37; 32])),
    )
    .await
    .unwrap();
    let handle = spawn(
        shard,
        Options {
            max_batch: 8,
            checkpoint_every: Duration::from_secs(3600),
        },
    );
    let scene = handle
        .run(Initialize {
            tenor_endpoint: tenor_url.clone(),
        })
        .await
        .unwrap()
        .unwrap();
    let author_document = document(
        AUTHOR,
        &author_key,
        &json!([
            {"id":"#atproto_pds", "type":"AtprotoPersonalDataServer", "serviceEndpoint":pds_url}
        ]),
    );
    let resolver: Arc<dyn IdentityResolver> = Arc::new(Directory(BTreeMap::from([
        (WORLD.into(), scene.document.clone()),
        (AUTHOR.into(), author_document),
        (
            OWNER.into(),
            document(
                OWNER,
                &author_key,
                &json!([
                    {"id":"#atproto_pds", "type":"AtprotoPersonalDataServer", "serviceEndpoint":pds_url}
                ]),
            ),
        ),
    ])));
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("test network policy");
    let hosting = Arc::new(
        Hosting::new(
            &"https://tenor.example".parse().unwrap(),
            vec![".motet.test".into()],
            "https://plc.example".into(),
            fetcher.clone(),
            Vec::new(),
        )
        .unwrap(),
    );
    let audience = hosting.audience().to_owned();
    let tenor_auth = motet_xrpc::service_auth::authenticate(
        Arc::clone(&resolver),
        Arc::new(move |aud| motet_tenor::api::accepts_audience(aud, &audience)),
    );
    let mode = Arc::new(Mutex::new(HostReply::Current));
    let tenor = motet_tenor::api::router(
        Arc::new(motet_tenor::api::State {
            shard: handle.clone(),
            records: motet_tenor::pds::Pds::new(fetcher.clone(), Arc::clone(&resolver)),
            hosting,
        }),
        tenor_auth,
    )
    .unwrap()
    .layer(axum::middleware::from_fn_with_state(Arc::clone(&mode), host_reply));
    let tenor_task = tokio::spawn(async move { axum::serve(tenor_listener, tenor).await.unwrap() });

    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let oauth = test_auth(&pool, &pds_url, &fetcher, &resolver);
    let mut grant = author_grant(&pds_url);
    let cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .unwrap();
    grant.did = OWNER.into();
    grant.access_token = OWNER.into();
    grant.handle = "owner.motet.test".into();
    let other_cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .unwrap();
    grant.access_token = "narrowed-owner".into();
    let narrowed_cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .unwrap();
    grant.did = AUTHOR.into();
    grant.handle = "author.motet.test".into();
    grant.access_token = "expired-legacy".into();
    grant.expires_at = Utc::now().timestamp() - 60;
    grant.scope = LEGACY_SCOPE.into();
    let legacy_cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .unwrap();
    let client = Arc::new(
        writes::client::Client::new(fetcher, Arc::clone(&resolver), &tenor_url, "did:web:tenor.example").unwrap(),
    );
    let fallback = motet_xrpc::service_auth::authenticate(resolver, Arc::new(|_| false));
    let app = api::router(
        Arc::new(api::State {
            pool: pool.clone(),
            auth: Arc::clone(&oauth),
            client: Arc::clone(&client),
        }),
        oauth.authenticate(fallback),
    )
    .unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "scene-controls-archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    indexer
        .ingest(&[Event::Record(RecordEvent {
            did: WORLD.into(),
            rev: scene.rev.clone(),
            collection: SCENE_COLLECTION.into(),
            rkey: SCENE.into(),
            action: Action::Create,
            cid: Some(scene.cid.clone()),
            record: Some(scene.value.clone()),
        })])
        .await
        .unwrap();

    check_controls(&app, Some(&other_cookie), Some(true)).await;
    check_controls(&app, Some(&cookie), Some(false)).await;
    check_controls(&app, None, None).await;
    let initial = snapshot(&handle, &tenor_url).await;
    let cast_input = json!({"world":WORLD, "scene":SCENE, "op":"remove-member",
        "swapRecord":scene.cid, "cast":[]});
    for method in ["setSceneCast", "closeScene"] {
        let mut input = cast_input.clone();
        if method == "closeScene" {
            input.as_object_mut().unwrap().remove("cast");
        }
        let (status, refused) = procedure(&app, &cookie, method, &input).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method}: {refused}");
        assert_eq!(
            snapshot(&handle, &tenor_url).await,
            initial,
            "a player cannot change the scene with the owner's authority"
        );
    }

    // Discovery is optional for old grants; refusing it must not revoke their established posting authority.
    let (status, unavailable) = json_response(query_controls(&app, Some(&legacy_cookie)).await).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "missing optional scope: {unavailable}");
    assert_eq!(unavailable["error"], "Forbidden");
    assert_eq!(
        pds.refreshes.load(Ordering::SeqCst),
        1,
        "the expired legacy grant really refreshed"
    );
    check_membership(&app, &legacy_cookie, &narrowed_cookie, &cookie, &other_cookie).await;
    let legacy_post = create_post(&app, &legacy_cookie).await;
    assert_eq!(
        legacy_post["status"], "admitted",
        "optional discovery cannot invalidate posting: {legacy_post}"
    );
    let before = create_post(&app, &cookie).await;
    assert_eq!(
        before["status"], "admitted",
        "the fixture member starts in the cast: {before}"
    );
    let update = successful_procedure(&app, &other_cookie, "setSceneCast", &cast_input);
    let removed = check_posting_stops(&app, &cookie, &pds, update, "NotInCast").await;
    assert_eq!(
        successful_procedure(&app, &other_cookie, "setSceneCast", &cast_input).await,
        removed,
        "a retry returns the original receipt despite its now-stale swapRecord"
    );
    let mut conflicting = cast_input.clone();
    conflicting["cast"] = json!([AUTHOR]);
    let (status, refused) = procedure(&app, &other_cookie, "setSceneCast", &conflicting).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a reused op cannot change its body: {refused}"
    );
    let mut stale = cast_input.clone();
    stale["op"] = json!("new-op-stale-cid");
    let (status, refused) = procedure(&app, &other_cookie, "setSceneCast", &stale).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "InvalidSwap");
    let removed_event = snapshot(&handle, &tenor_url).await;
    let removed_record = event_record(&removed_event);
    assert_eq!(removed_record["cast"], json!([OWNER]));
    check_projection(&pool, &archive, &mut indexer, &app, &removed_event, &initial).await;

    let restore_input = json!({"world":WORLD, "scene":SCENE, "op":"restore-member",
        "swapRecord":removed["cid"], "cast":[AUTHOR]});
    let restored = successful_procedure(&app, &other_cookie, "setSceneCast", &restore_input).await;
    let restored_event = snapshot(&handle, &tenor_url).await;
    assert_eq!(create_post(&app, &cookie).await["status"], "admitted");
    let close_input = json!({"world":WORLD, "scene":SCENE, "op":"close-scene", "swapRecord":restored["cid"]});
    let update = successful_procedure(&app, &other_cookie, "closeScene", &close_input);
    let closed = check_posting_stops(&app, &cookie, &pds, update, "SceneClosed").await;
    assert_eq!(
        successful_procedure(&app, &other_cookie, "closeScene", &close_input).await,
        closed,
        "closing retries return the first receipt rather than rechecking the obsolete swap"
    );
    assert_eq!(closed["scene"], SCENE);
    assert_eq!(closed["uri"], removed["uri"], "controls update the same public record");
    let mut after_close_cast = restore_input.clone();
    after_close_cast["op"] = json!("new-cast-after-close");
    after_close_cast["swapRecord"] = closed["cid"].clone();
    let (status, refused) = procedure(&app, &other_cookie, "setSceneCast", &after_close_cast).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["error"], "SceneClosed");
    let closed_event = snapshot(&handle, &tenor_url).await;
    assert_eq!(event_record(&closed_event)["state"], "closed");
    check_projection(&pool, &archive, &mut indexer, &app, &closed_event, &restored_event).await;
    // A tenor without the capability still supports Free scene creation and retries.
    *mode.lock().await = HostReply::Legacy;
    let placed = check_scene_places(&app, &other_cookie, &tenor_url).await;
    relocation::check_move(
        &app,
        &other_cookie,
        &cookie,
        &narrowed_cookie,
        &tenor_url,
        &mode,
        &placed,
    )
    .await;
    check_ordered_opening(&app, &other_cookie, &narrowed_cookie, &tenor_url, &handle, &mode).await;
    check_character_cast(&app, &other_cookie, &cookie, &tenor_url, &mode, &pds, &mut indexer).await;
    check_deletion(&app, &other_cookie, &tenor_url).await;
    pds_task.abort();
    tenor_task.abort();
}

// An older grant or a provider refusal must offer renewal without revoking posting rights.
// A World denial must not send a player back to their provider for owner privileges.
async fn check_membership(app: &axum::Router, legacy: &str, narrowed: &str, player: &str, owner: &str) {
    let member = json!({"world":WORLD, "action":"status", "actor":AUTHOR});
    let roster = json!({"world":WORLD, "action":"status", "actor":OWNER});
    for (cookie, method, input) in [
        (legacy, "listMemberWorlds", &json!({})),
        (legacy, "membership", &member),
        (narrowed, "membership", &roster),
    ] {
        let (status, reply) = procedure(app, cookie, method, input).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method}: {reply}");
        assert_eq!(reply.get("error"), Some(&json!("OAuthSessionRequired")));
    }
    let invite = json!({"world":WORLD, "action":"invite", "actor":AUTHOR, "op":"not-owner",
        "member":"did:plc:cccccccccccccccccccccccc"});
    let (status, reply) = procedure(app, player, "membership", &invite).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(reply.get("error"), Some(&json!("Forbidden")));
    let current = successful_procedure(app, owner, "membership", &roster).await;
    assert_eq!(current.get("status"), Some(&json!("owner")));
    assert_eq!(current.get("invitations"), Some(&json!([])));
}

async fn procedure(app: &axum::Router, cookie: &str, method: &str, input: &Value) -> (StatusCode, Value) {
    let request = Request::post(format!("/xrpc/at.motet.pilot.{method}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, format!("__Host-motet_session={cookie}"))
        .header(header::CONTENT_TYPE, "application/json");
    let request = if cookie.contains('.') || method == "listMemberWorlds" {
        request.header("X-Motet-Account", AUTHOR)
    } else if method == "membership" {
        let actor = input
            .get("actor")
            .and_then(Value::as_str)
            .expect("membership request names its actor");
        request.header("X-Motet-Account", actor)
    } else if matches!(method, "manageWorld" | "deleteWorld")
        || (method == "openScene" && input.get("turnDays").is_some())
    {
        request.header("X-Motet-Account", OWNER)
    } else {
        request
    };
    let request = request
        .body(Body::from(input.to_string()))
        .expect("fixture procedure request is valid");
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("fixture router is infallible");
    if matches!(method, "membership" | "listMemberWorlds" | "applications" | "campaign") {
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    }
    json_response(response).await
}

async fn successful_procedure(app: &axum::Router, cookie: &str, method: &str, input: &Value) -> Value {
    let (status, body) = procedure(app, cookie, method, input).await;
    assert_eq!(status, StatusCode::OK, "{method}: {body}");
    body
}

fn post_input() -> Value {
    json!({
        "op":atproto_record::tid::Tid::new().to_string(), "world":WORLD, "scene":SCENE,
        "body":"A real published post tests current scene authority", "register":"in-character"
    })
}

async fn create_post(app: &axum::Router, cookie: &str) -> Value {
    successful_procedure(app, cookie, "createPost", &post_input()).await
}

async fn check_posting_stops(
    app: &axum::Router,
    player: &str,
    pds: &AuthorPds,
    change: impl Future<Output = Value>,
    reason: &str,
) -> Value {
    // Once the PDS has written the record, only the tenor can keep it out of the scene.
    let input = post_input();
    let publishing = successful_procedure(app, player, "createPost", &input);
    let (refused, receipt) = pds.created.both(publishing, Box::pin(change)).await;
    assert_eq!(
        refused.get("status").and_then(Value::as_str),
        Some("refused"),
        "{refused}"
    );
    assert_eq!(refused.get("reason").and_then(Value::as_str), Some(reason));

    // A fresh request must respect the new public record before the projection
    // catches up. An exact retry still returns the original refusal receipt.
    let count = pds.posts.lock().await.len();
    let (status, reply) = procedure(app, player, "createPost", &post_input()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{reply}");
    assert_eq!(successful_procedure(app, player, "createPost", &input).await, refused);
    assert_eq!(pds.posts.lock().await.len(), count);
    receipt
}

// Old tenors accept the request but discard turnDays. Refuse before a write,
// and never treat a remote claim of incompatibility as proof it didn't commit.
async fn check_ordered_opening(
    app: &axum::Router,
    owner: &str,
    narrowed: &str,
    tenor: &str,
    handle: &motet_tenor::shard::Handle,
    mode: &Mutex<HostReply>,
) {
    let input = json!({
        "world": WORLD, "op": "take-turns", "title": "Watch", "turnDays": 7, "cast": [AUTHOR, OWNER]
    });
    let before = snapshot(handle, tenor).await;
    let (status, error) = procedure(app, narrowed, "openScene", &input).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
    assert_eq!(error.get("error"), Some(&json!("OAuthSessionRequired")));
    for unsupported in [HostReply::Legacy, HostReply::Disabled] {
        *mode.lock().await = unsupported;
        let (status, error) = procedure(app, owner, "openScene", &input).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error.get("error"), Some(&json!("OrderedTurnsUnavailable")));
        assert_eq!(snapshot(handle, tenor).await, before, "no public scene was written");
    }

    *mode.lock().await = HostReply::HideReceipt;
    let (status, error) = procedure(app, owner, "openScene", &input).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{error}");
    assert_eq!(error.get("error"), Some(&json!("UpstreamFailure")));
    let committed = snapshot(handle, tenor).await;
    assert_ne!(committed, before, "the World already published the scene");

    *mode.lock().await = HostReply::Legacy;
    let (status, error) = procedure(app, owner, "openScene", &input).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error.get("error"), Some(&json!("OrderedTurnsUnavailable")));
    *mode.lock().await = HostReply::Current;
    let opened = successful_procedure(app, owner, "openScene", &input).await;
    assert_eq!(
        snapshot(handle, tenor).await,
        committed,
        "a retry must not publish twice"
    );
    let value = published_opening(tenor, &opened).await;
    assert_eq!(value.get("turnDays"), Some(&json!(7)));
    assert_eq!(value.get("cast"), Some(&json!([AUTHOR, OWNER])));
}

// An older host could silently discard a role. A stale projection must not let
// a player publish the wrong character or fill in a deleted card's old name.
async fn check_character_cast(
    app: &axum::Router,
    owner: &str,
    player: &str,
    tenor: &str,
    mode: &Mutex<HostReply>,
    pds: &AuthorPds,
    indexer: &mut Indexer,
) {
    let key = "3jzfcijpj2z2a";
    let collection = "at.motet.pilot.character";
    let uri = format!("at://{AUTHOR}/{collection}/{key}");
    let open = json!({"op":"roles","world":WORLD,"title":"Harbour","cast":[AUTHOR],"characters":[uri]});
    *mode.lock().await = HostReply::Legacy;
    let (_, reply) = procedure(app, owner, "openScene", &open).await;
    assert_eq!(reply.get("error"), Some(&json!("CharacterCastUnavailable")));
    *mode.lock().await = HostReply::Current;
    let opened = successful_procedure(app, owner, "openScene", &open).await;
    let scene = opened.get("scene").and_then(Value::as_str).expect("scene record key");
    let cid = opened.get("cid").and_then(Value::as_str).expect("scene receipt CID");
    let value = published_opening(tenor, &opened).await;
    assert_eq!(value.get("characters"), Some(&json!([uri])));

    let clear = json!({"op":"clear","world":WORLD,"scene":scene,"cast":[AUTHOR],"characters":[],"swapRecord":cid});
    *mode.lock().await = HostReply::Disabled;
    let (_, reply) = procedure(app, owner, "setSceneCast", &clear).await;
    assert_eq!(reply.get("error"), Some(&json!("CharacterCastUnavailable")));
    *mode.lock().await = HostReply::Current;
    let op = atproto_record::tid::Tid::new().to_string();
    let post = json!({"op":op,"world":WORLD,"scene":scene,
        "body":"Wait here.","register":"in-character"});
    let (_, refused) = procedure(app, player, "createPost", &post).await;
    assert_eq!(refused.get("error"), Some(&json!("InvalidCharacter")));
    assert!(!pds.posts.lock().await.contains_key(&op));

    let card = json!({"$type":collection,"name":"Tern","createdAt":"2026-10-26T00:00:00Z"});
    let mut entry = RecordEvent {
        did: AUTHOR.into(),
        rev: key.into(),
        collection: collection.into(),
        rkey: key.into(),
        action: Action::Create,
        cid: Some(
            atproto_dasl::compute_cid_from_json(&card)
                .expect("valid character")
                .to_string(),
        ),
        record: Some(card),
    };
    indexer
        .ingest(&[
            Event::Record(RecordEvent {
                did: WORLD.into(),
                rev: atproto_record::tid::Tid::new().to_string(),
                collection: SCENE_COLLECTION.into(),
                rkey: scene.into(),
                action: Action::Create,
                cid: Some(cid.into()),
                record: Some(value),
            }),
            Event::Record(entry.clone()),
        ])
        .await
        .expect("project signed scene and card");
    let page = async || {
        let request = Request::get(format!("/xrpc/at.motet.pilot.getScene?actor={WORLD}&scene={scene}"))
            .body(Body::empty())
            .expect("scene request");
        let (status, page) = json_response(app.clone().oneshot(request).await.expect("scene response")).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page.pointer("/scene/value/characters"), Some(&json!([uri])));
        page
    };
    assert_eq!(
        page().await.get("characters"),
        Some(&json!([{"uri":uri,"name":"Tern"}]))
    );
    entry.rev = "3jzfcijpj2z2b".into();
    entry.action = Action::Delete;
    entry.cid = None;
    entry.record = None;
    indexer.ingest(&[Event::Record(entry)]).await.expect("delete character");
    assert!(page().await.get("characters").is_none());

    successful_procedure(app, owner, "setSceneCast", &clear).await;
    assert_eq!(
        successful_procedure(app, player, "createPost", &post)
            .await
            .get("status"),
        Some(&json!("admitted"))
    );
}

// Dropping or swapping the selected IDs would misfile the public scene. A retry
// with different places must not silently return the first scene's receipt.
async fn check_scene_places(app: &axum::Router, owner: &str, tenor: &str) -> Value {
    let get = json!({"world":WORLD,"actor":OWNER,"action":"get"});
    let current = successful_procedure(app, owner, "manageWorld", &get).await;
    let save = json!({
        "world": WORLD, "actor": OWNER, "action": "save", "op": "places", "revision": current.get("revision").expect("current settings revision"),
        "details": {"displayName":"City gates", "joinPolicy":"invite", "config":{
            "locations":[{"id":"3jzfcijpj2z2a","name":"Gatehouse"}],
            "arcs":[{"id":"3jzfcijpj2z2b","name":"Watch duty"}]
        }}
    });
    successful_procedure(app, owner, "manageWorld", &save).await;
    let input = json!({
        "world": WORLD, "op": "at-the-gate", "title": "At the gate",
        "location": "3jzfcijpj2z2a", "arc": "3jzfcijpj2z2b"
    });
    let opened = successful_procedure(app, owner, "openScene", &input).await;
    assert_eq!(successful_procedure(app, owner, "openScene", &input).await, opened);
    let value = published_opening(tenor, &opened).await;
    for key in ["location", "arc"] {
        assert_eq!(value.get(key), input.get(key));
        let mut changed = input.clone();
        *changed.get_mut(key).expect("selected place") = json!("3jzfcijpj2z2c");
        let (status, reply) = procedure(app, owner, "openScene", &changed).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "changed {key}: {reply}");
        *changed.get_mut("op").expect("operation") = json!(format!("bad-{key}"));
        let (status, reply) = procedure(app, owner, "openScene", &changed).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "unknown {key}: {reply}");
        *changed.get_mut(key).expect("selected place") = json!("bad/key");
        let (status, reply) = procedure(app, owner, "openScene", &changed).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "bad {key}: {reply}");
    }
    opened
}

// A form for one account must not delete as another. Afterwards the host must
// report the account deleted, which is what hides it from public pages.
async fn check_deletion(app: &axum::Router, owner: &str, tenor: &str) {
    let forged = json!({"world":WORLD, "actor":AUTHOR});
    assert_eq!(
        procedure(app, owner, "deleteWorld", &forged).await.0,
        StatusCode::FORBIDDEN
    );
    let input = json!({"world":WORLD, "actor":OWNER});
    for _ in 0..2 {
        assert_eq!(
            successful_procedure(app, owner, "deleteWorld", &input).await,
            json!({"world":WORLD})
        );
    }
    let status: Value = reqwest::Client::new()
        .get(format!("{tenor}/xrpc/com.atproto.sync.getRepoStatus"))
        .query(&[("did", WORLD)])
        .send()
        .await
        .expect("tenor reports the account")
        .json()
        .await
        .expect("account status");
    assert_eq!(status, json!({"did":WORLD, "active":false, "status":"deleted"}));
}

async fn published_opening(tenor: &str, opened: &Value) -> Value {
    let scene = opened.get("scene").and_then(Value::as_str).expect("scene record key");
    let mut record = public_scene(tenor, scene).await;
    assert_eq!(
        record.get("cid").expect("published CID"),
        opened.get("cid").expect("receipt CID")
    );
    record.get_mut("value").expect("published scene").take()
}

async fn public_scene(tenor: &str, scene: &str) -> Value {
    reqwest::Client::new()
        .get(format!("{tenor}/xrpc/com.atproto.repo.getRecord"))
        .query(&[("repo", WORLD), ("collection", SCENE_COLLECTION), ("rkey", scene)])
        .send()
        .await
        .expect("tenor serves the published scene")
        .error_for_status()
        .expect("published scene exists")
        .json()
        .await
        .expect("published scene response is JSON")
}

async fn snapshot(handle: &motet_tenor::shard::Handle, tenor: &str) -> Event {
    let record = public_scene(tenor, SCENE).await;
    let head = repo::head(handle.reader(), &Did::new(WORLD))
        .await
        .expect("repository head is readable")
        .expect("fixture World has a repository");
    Event::Record(RecordEvent {
        did: WORLD.into(),
        rev: head.rev.to_string(),
        collection: SCENE_COLLECTION.into(),
        rkey: SCENE.into(),
        action: Action::Update,
        cid: Some(
            record
                .get("cid")
                .and_then(Value::as_str)
                .expect("published scene has a CID")
                .into(),
        ),
        record: Some(record.get("value").expect("published scene has a value").clone()),
    })
}

fn event_record(event: &Event) -> &Value {
    let Event::Record(record) = event else {
        panic!("scene snapshot is a record event")
    };
    record.record.as_ref().expect("scene snapshot includes its record")
}

// Real published records supply the oracle; an old delivery must not restore an obsolete cast or reopen a scene.
async fn check_projection(
    pool: &sqlx::PgPool,
    archive: &Archive,
    indexer: &mut Indexer,
    app: &axum::Router,
    current: &Event,
    stale: &Event,
) {
    indexer
        .ingest(&[current.clone(), current.clone(), stale.clone()])
        .await
        .expect("archive accepts scene redelivery");
    let Event::Record(record) = current else {
        panic!("scene snapshot is a record event")
    };
    let expected = json!({"uri":record.uri(), "cid":record.cid, "value":record.record});
    for rebuild in [false, true] {
        if rebuild {
            projection::rebuild(pool, archive)
                .await
                .expect("scene projections rebuild from the archive");
        }
        let request = Request::get(format!("/xrpc/at.motet.pilot.getScene?actor={WORLD}&scene={SCENE}"))
            .body(Body::empty())
            .expect("fixture public read request is valid");
        let (status, page) = json_response(
            app.clone()
                .oneshot(request)
                .await
                .expect("fixture router is infallible"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(
            page.get("scene"),
            Some(&expected),
            "latest published cast/state survives redelivery and rebuild"
        );
        let request = Request::get(format!("/xrpc/at.motet.pilot.listScenes?actor={WORLD}"))
            .body(Body::empty())
            .expect("fixture public read request is valid");
        let (status, listing) = json_response(
            app.clone()
                .oneshot(request)
                .await
                .expect("fixture router is infallible"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{listing}");
        assert_eq!(
            listing.get("scenes"),
            Some(&json!([expected])),
            "listing agrees with the individual scene"
        );
    }
}

async fn query_controls(app: &axum::Router, cookie: Option<&str>) -> Response {
    let mut request = Request::get(format!("/xrpc/at.motet.pilot.getSceneControls?world={WORLD}"));
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, format!("__Host-motet_session={cookie}"));
    }
    app.clone()
        .oneshot(request.body(Body::empty()).expect("controls query request is valid"))
        .await
        .expect("fixture router is infallible")
}

// Permission responses are personal; public caching could expose the owner's controls to a player.
async fn check_controls(app: &axum::Router, cookie: Option<&str>, permitted: Option<bool>) {
    let response = query_controls(app, cookie).await;
    if let Some(permitted) = permitted {
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("personalized response has a cache policy"),
            "private, no-store"
        );
        let (status, controls) = json_response(response).await;
        assert_eq!(status, StatusCode::OK, "{controls}");
        assert_eq!(
            controls,
            json!({
                "setCast":permitted, "close":permitted, "characterCast":true, "exactPublicEdits":true, "moveScene":true
            })
        );
    } else {
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

async fn refresh(State(pds): State<Arc<AuthorPds>>, headers: HeaderMap, body: String) -> Response {
    let form: BTreeMap<_, _> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    assert_eq!(form.get("grant_type").map(String::as_str), Some("refresh_token"));
    assert_eq!(
        form.get("refresh_token").map(String::as_str),
        Some("test-refresh-token")
    );
    let key =
        to_public(&KeyData::new(KeyType::P256Private, vec![3; 32])).expect("fixture DPoP key has a public component");
    let proof = headers
        .get("dpop")
        .expect("refresh includes a DPoP proof")
        .to_str()
        .expect("DPoP proof is text");
    let claims = verify(proof, &key).expect("refresh carries a signed DPoP proof");
    assert_eq!(claims.jose.http_method.as_deref(), Some("POST"));
    if claims.jose.nonce.as_deref() != Some("refresh-nonce") {
        let mut response = (StatusCode::UNAUTHORIZED, Json(json!({"error":"use_dpop_nonce"}))).into_response();
        response
            .headers_mut()
            .insert("dpop-nonce", HeaderValue::from_static("refresh-nonce"));
        return response;
    }
    pds.refreshes.fetch_add(1, Ordering::SeqCst);
    let mut response = Json(json!({
        "access_token":"legacy-author", "refresh_token":"refreshed-legacy", "token_type":"DPoP",
        "expires_in":600, "scope":LEGACY_SCOPE, "sub":AUTHOR
    }))
    .into_response();
    response
        .headers_mut()
        .insert("dpop-nonce", HeaderValue::from_static("refresh-nonce"));
    response
}
