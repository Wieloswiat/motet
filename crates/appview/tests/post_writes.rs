//! Posts cross the real AppView router, PostgreSQL outbox and tenor shard.
//! The PDS is a controllable HTTP boundary so failures and read-back lag can
//! be induced without replacing either service's admission decisions.

#[path = "post_writes/archive.rs"]
mod archive;
#[path = "post_writes/fences.rs"]
mod fences;
#[path = "post_writes/replies.rs"]
mod replies;
#[path = "post_writes/scene_tools.rs"]
mod scene_tools;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use atproto_space::space_repo::OpAction;
use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{Duration as ChronoDuration, Utc};
use motet_appview::MIGRATOR;
use motet_appview::api;
use motet_appview::auth::{
    self,
    pds::Grant,
    store::{SessionRef, SessionStore},
};
use motet_appview::outbox;
use motet_appview::outbox::cutoff::{self, CloseResult, StartedClosing};
use motet_appview::writes::client::Client;
use motet_net::{Fetcher, Policy};
use motet_rules::world::Command;
use motet_rules::{Cid, Did, OperationId, SceneId, StrongRef};
use motet_tenor::admission::{FetchError, Fetched, PublicFields, Records};
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::publication::{self, PublicationError};
use motet_tenor::repo::{self, Write};
use motet_tenor::shard::{Handle, Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::{self, ProfileInput, SpaceError, SpaceWrite};
use motet_tenor::store::keys;
use motet_tenor::world::{Status, WorldInfo};
use motet_xrpc::Caller;
use motet_xrpc::server::Authenticate;
use object_store::ObjectStore;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tower::ServiceExt as _;

const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const OTHER_WORLD: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const OWNER: &str = "did:web:owner.example";
const AUTHOR: &str = "did:web:alice.example";
const OTHER_AUTHOR: &str = "did:web:bob.example";
const SCENE: &str = "scene";
const SPACE_ONLY_SCENE: &str = "space-only";
const ORIGIN: &str = "https://motet.example";
const SUBMIT: &str = "at.motet.pilot.play.submitAdmission";

fn document(did: &str, key: &KeyData) -> Document {
    let public = to_public(key).expect("public key").to_string();
    serde_json::from_value(json!({
        "id": did,
        "verificationMethod": [{"id": format!("{did}#atproto"), "type": "Multikey", "controller": did,
            "publicKeyMultibase": public.strip_prefix("did:key:").expect("did:key encoding")}]
    }))
    .expect("identity document")
}

#[derive(Clone)]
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

struct Initialize(&'static str, &'static str);

impl Op for Initialize {
    type Output = ();
    type Error = PublicationError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), Self::Error> {
        let world = Did::new(self.0);
        txn.begin_world(world.clone(), 1).expect("fresh World");
        let signing = txn.generate_key(&world, Purpose::Signing).expect("signing key");
        txn.generate_key(&world, Purpose::Kem).expect("KEM key");
        let info = WorldInfo {
            did: world.clone(),
            owner: Did::new(OWNER),
            handle: self.1.into(),
            epoch: 1,
            status: Status::Active,
            created: atproto_record::datetime::Datetime::now().into_string(),
            document: document(self.0, &signing),
        };
        txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
        txn.put(keys::handle(self.1), self.0.as_bytes().into());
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
        let members = spaces::world_space(&world, spaces::MEMBERS).expect("members Space");
        spaces::write_as_world(
            txn,
            &members,
            vec![
                SpaceWrite::create("group.opensocial.role", "player", &json!({"displayName":"Player"}))?,
                SpaceWrite::create(
                    "group.opensocial.membership",
                    AUTHOR,
                    &json!({"member":AUTHOR,"roles":["player"],"createdAt":"2026-10-26T00:00:00Z"}),
                )?,
                SpaceWrite::create(
                    "group.opensocial.membership",
                    OTHER_AUTHOR,
                    &json!({"member":OTHER_AUTHOR,"roles":["player"],"createdAt":"2026-10-26T00:00:00Z"}),
                )?,
            ],
        )
        .await?;
        let record = public_scene("open", &[OWNER, AUTHOR, OTHER_AUTHOR]);
        repo::commit(
            txn,
            &world,
            vec![Write::Create {
                collection: "at.motet.pilot.scene".parse().expect("scene NSID"),
                rkey: SCENE.into(),
                record: repo::record_from_json(&record).expect("scene record"),
            }],
            None,
        )
        .await?;
        txn.command(
            world,
            OperationId::new("setup-scene"),
            Command::OpenScene {
                scene: SceneId::new(SCENE),
                cast: BTreeSet::from([Did::new(OWNER), Did::new(AUTHOR), Did::new(OTHER_AUTHOR)]),
            },
        )
        .await?
        .expect("scene opens");
        Ok(())
    }
}

struct AddSpaceOnlyScene;

impl Op for AddSpaceOnlyScene {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), Self::Error> {
        let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("members Space");
        let scene = json!({"$type":"at.motet.pilot.scene","title":"Members only","state":"open",
            "cast":[OWNER,AUTHOR],"openedBy":OWNER,"createdAt":"2026-10-26T00:00:00Z"});
        spaces::write_as_world(
            txn,
            &members,
            vec![SpaceWrite::create("at.motet.pilot.scene", SPACE_ONLY_SCENE, &scene)?],
        )
        .await?;
        Ok(())
    }
}

struct RemoveAuthor;

impl Op for RemoveAuthor {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), Self::Error> {
        let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("members Space");
        spaces::write_as_world(
            txn,
            &members,
            vec![SpaceWrite {
                action: OpAction::Delete,
                collection: "group.opensocial.membership".into(),
                rkey: AUTHOR.into(),
                value: None,
                swap: None,
            }],
        )
        .await?;
        Ok(())
    }
}

struct SceneCheckPause {
    reached: tokio::sync::oneshot::Sender<()>,
    resume: tokio::sync::oneshot::Receiver<()>,
}

struct Network {
    key: KeyData,
    fail_pds: AtomicBool,
    lose_pds_response: AtomicBool,
    omit_pds_cid: AtomicBool,
    lag_pds_reads: AtomicBool,
    conflict_pds: AtomicBool,
    reads: AtomicUsize,
    fail_tenor: AtomicBool,
    lose_tenor_response: AtomicBool,
    controls_override: Mutex<Option<Value>>,
    next_tool_check: Mutex<Option<Value>>,
    fail_scene_check: AtomicBool,
    scene_replies: Mutex<VecDeque<Option<(StatusCode, Value)>>>,
    world_config: Mutex<Option<(StatusCode, Value)>>,
    scene_check_pause: Mutex<Option<SceneCheckPause>>,
    refresh_pause: Mutex<Option<SceneCheckPause>>,
    nonce_pause: Mutex<Option<SceneCheckPause>>,
    create_pause: Mutex<Option<SceneCheckPause>>,
    service_token_pause: Mutex<Option<SceneCheckPause>>,
    tenor_faults: Mutex<VecDeque<StatusCode>>,
    failing_op: Mutex<Option<String>>,
    visible: AtomicBool,
    writes: AtomicUsize,
    tokens: AtomicUsize,
    token_ids: Mutex<Vec<String>>,
    records: Mutex<BTreeMap<String, Fetched>>,
    values: Mutex<BTreeMap<String, Value>>,
    submissions: Mutex<Vec<Value>>,
}

#[derive(Clone)]
struct AuthorRepo(Arc<Network>);

impl Records for AuthorRepo {
    fn fetch(&self, post: &StrongRef) -> impl Future<Output = Result<Option<Fetched>, FetchError>> + Send {
        let record = if self.0.visible.load(Ordering::SeqCst) {
            self.0.records.lock().expect("records").get(post.uri.as_str()).cloned()
        } else {
            None
        };
        std::future::ready(Ok(record))
    }
}

async fn pause_request(slot: &Mutex<Option<SceneCheckPause>>) -> bool {
    let pause = slot.lock().expect("request pause").take();
    if let Some(pause) = pause {
        pause.reached.send(()).expect("test observes the request");
        pause.resume.await.expect("test releases the request");
        true
    } else {
        false
    }
}

fn nonce(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("dpop-nonce", HeaderValue::from_static("nonce"));
    response
}

fn fetched(author: &str, cid: String, record: &Value) -> Fetched {
    Fetched {
        cid: Cid::new(cid),
        author: Did::new(author),
        world: Did::new(record["world"].as_str().expect("World")),
        scene: SceneId::new(record["scene"].as_str().expect("scene")),
        register: record["register"].as_str().expect("register").to_owned(),
        character: record["character"].as_str().map(str::to_owned),
        member_character: None,
        public: PublicFields::default(),
        roll: serde::Deserialize::deserialize(&record["roll"]).expect("roll request"),
    }
}

async fn write_record(
    State(network): State<Arc<Network>>,
    path: axum::extract::OriginalUri,
    Json(input): Json<Value>,
) -> Response {
    let update = path.0.path() == "/xrpc/com.atproto.repo.putRecord";
    network.writes.fetch_add(1, Ordering::SeqCst);
    if pause_request(&network.nonce_pause).await {
        let mut response = nonce((StatusCode::UNAUTHORIZED, Json(json!({"error":"use_dpop_nonce"}))).into_response());
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("DPoP error=\"use_dpop_nonce\""),
        );
        return response;
    }
    pause_request(&network.create_pause).await;
    if network.fail_pds.load(Ordering::SeqCst) {
        return nonce((StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":"Unavailable"}))).into_response());
    }
    let author = input.get("repo").and_then(Value::as_str).expect("repo");
    assert!(author == AUTHOR || author == OTHER_AUTHOR);
    assert_eq!(
        input.get("collection").and_then(Value::as_str),
        Some("at.motet.pilot.post")
    );
    let record = input.get("record").expect("record");
    let world = record.get("world").and_then(Value::as_str).expect("World");
    assert!(matches!(world, WORLD | OTHER_WORLD));
    assert_eq!(record.get("scene").and_then(Value::as_str), Some(SCENE));
    let rkey = input.get("rkey").and_then(Value::as_str).expect("create-only key");
    assert!(
        rkey.parse::<atproto_record::tid::Tid>().is_ok(),
        "post key must be a TID"
    );
    let uri = format!("at://{author}/at.motet.pilot.post/{rkey}");
    let cid =
        atproto_dasl::cid::compute_cid(&atproto_dasl::to_vec_from_json(record).expect("record DRISL")).to_string();
    if network.conflict_pds.swap(false, Ordering::SeqCst) {
        let mut existing = record.clone();
        existing
            .as_object_mut()
            .expect("record object")
            .insert("body".into(), json!("Already here"));
        let cid = atproto_dasl::cid::compute_cid(&atproto_dasl::to_vec_from_json(&existing).expect("record DRISL"))
            .to_string();
        network
            .records
            .lock()
            .expect("records")
            .insert(uri.clone(), fetched(author, cid, &existing));
        network.values.lock().expect("record values").insert(uri, existing);
        return nonce((StatusCode::BAD_REQUEST, Json(json!({"error":"RecordAlreadyExists"}))).into_response());
    }
    let mut records = network.records.lock().expect("records");
    let saved = if update {
        let Some(expected) = records.get(&uri) else {
            return nonce((StatusCode::BAD_REQUEST, Json(json!({"error":"RecordNotFound"}))).into_response());
        };
        if input.get("swapRecord").and_then(Value::as_str) != Some(expected.cid.as_str()) {
            return nonce((StatusCode::BAD_REQUEST, Json(json!({"error":"InvalidSwap"}))).into_response());
        }
        let pin = StrongRef::new(motet_rules::RecordUri::new(&uri), Cid::new(&cid));
        Fetched::public_post(&pin, record.clone()).expect("valid conditional update")
    } else {
        if records.contains_key(&uri) {
            return nonce((StatusCode::BAD_REQUEST, Json(json!({"error":"RecordAlreadyExists"}))).into_response());
        }
        if record.get("rollPrompt").is_some() || record.get("npc").is_some() {
            let pin = StrongRef::new(motet_rules::RecordUri::new(&uri), Cid::new(&cid));
            Fetched::public_post(&pin, record.clone()).expect("valid scene choices")
        } else {
            fetched(author, cid.clone(), record)
        }
    };
    records.insert(uri.clone(), saved);
    drop(records);
    network
        .values
        .lock()
        .expect("record values")
        .insert(uri.clone(), record.clone());
    if network.omit_pds_cid.swap(false, Ordering::SeqCst) {
        return nonce(Json(json!({"uri":uri})).into_response());
    }
    if network.lose_pds_response.swap(false, Ordering::SeqCst) {
        let dropped = futures::stream::once(async {
            Err::<bytes::Bytes, _>(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "lost response",
            ))
        });
        return nonce((StatusCode::OK, Body::from_stream(dropped)).into_response());
    }
    nonce(Json(json!({"uri":uri,"cid":cid})).into_response())
}

async fn refresh_token(State(network): State<Arc<Network>>) -> Response {
    pause_request(&network.refresh_pause).await;
    let scope = concat!(
        "atproto repo:at.motet.pilot.post repo:at.motet.pilot.profile repo:at.motet.pilot.character ",
        "rpc?lxm=at.motet.pilot.tenor.reserveWorld&lxm=at.motet.pilot.tenor.createWorld",
        "&lxm=at.motet.pilot.play.openScene&lxm=at.motet.pilot.play.setSceneCast",
        "&lxm=at.motet.pilot.play.closeScene&lxm=at.motet.pilot.play.submitAdmission&aud=*",
    );
    nonce(
        Json(
            json!({"access_token":"refreshed", "token_type":"DPoP", "expires_in":600,
       "scope":scope, "sub":AUTHOR}),
        )
        .into_response(),
    )
}

async fn get_record(State(network): State<Arc<Network>>, Query(query): Query<HashMap<String, String>>) -> Response {
    network.reads.fetch_add(1, Ordering::SeqCst);
    let author = query.get("repo").map(String::as_str).expect("repo");
    assert!(author == AUTHOR || author == OTHER_AUTHOR);
    assert_eq!(query.get("collection").map(String::as_str), Some("at.motet.pilot.post"));
    let rkey = query.get("rkey").expect("record key");
    let uri = format!("at://{author}/at.motet.pilot.post/{rkey}");
    let records = network.records.lock().expect("records");
    let values = network.values.lock().expect("record values");
    match (records.get(&uri), values.get(&uri)) {
        (Some(record), Some(value)) if !network.lag_pds_reads.load(Ordering::SeqCst) => {
            nonce(Json(json!({"uri":uri,"cid":record.cid.as_str(),"value":value})).into_response())
        }
        _ => nonce((StatusCode::BAD_REQUEST, Json(json!({"error":"RecordNotFound"}))).into_response()),
    }
}

fn token(key: &KeyData, author: &str, audience: &str, method: &str) -> (String, String) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    let jti = uuid::Uuid::now_v7().to_string();
    let mut claims = Claims::new(JoseClaims {
        issuer: Some(author.into()),
        audience: Some(audience.into()),
        issued_at: Some(now),
        json_web_token_id: Some(jti.clone()),
        expiration: Some(now + 60),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), method.into());
    let signed = mint(key, &Header::try_from(key.clone()).expect("JWT header"), &claims).expect("service token");
    (signed, jti)
}

async fn service_token(
    State(network): State<Arc<Network>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    pause_request(&network.service_token_pause).await;
    network.tokens.fetch_add(1, Ordering::SeqCst);
    let audience = query.get("aud").expect("audience");
    let method = query.get("lxm").expect("method");
    assert!(matches!(
        audience.strip_suffix("#motet_tenor"),
        Some(WORLD | OTHER_WORLD)
    ));
    assert!(matches!(
        method.as_str(),
        SUBMIT | "at.motet.pilot.play.getSceneControls" | scene_tools::TOOLS
    ));
    let author = match headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()) {
        Some("DPoP other-access-private") => OTHER_AUTHOR,
        Some("DPoP access-private" | "DPoP fresh" | "DPoP refreshed") => AUTHOR,
        other => panic!("unexpected PDS access token: {other:?}"),
    };
    let (signed, jti) = token(&network.key, author, audience, method);
    network.token_ids.lock().expect("token IDs").push(jti);
    nonce(Json(json!({"token":signed})).into_response())
}

fn assert_distinct_tokens(network: &Network) {
    let ids = network.token_ids.lock().expect("token IDs");
    assert!(ids.len() >= 2, "a retry must ask the PDS for a fresh token");
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
}

#[derive(Clone)]
struct TenorProxy {
    router: axum::Router,
    network: Arc<Network>,
}

async fn public_record(
    State(proxy): State<TenorProxy>,
    Query(query): Query<HashMap<String, String>>,
    request: Request,
) -> Response {
    assert!(!request.headers().contains_key(header::AUTHORIZATION));
    if query.get("collection").map(String::as_str) == Some("at.motet.pilot.worldConfig") {
        if query.get("repo").map(String::as_str) == Some(WORLD)
            && query.get("rkey").map(String::as_str) == Some("self")
            && let Some((status, body)) = proxy.network.world_config.lock().expect("World config").as_ref()
        {
            return (*status, Json(body)).into_response();
        }
        return proxy.router.oneshot(request).await.expect("public World config");
    }
    pause_request(&proxy.network.scene_check_pause).await;
    let reply = proxy
        .network
        .scene_replies
        .lock()
        .expect("scene replies")
        .pop_front()
        .flatten();
    if let Some((status, body)) = reply {
        return (status, Json(body)).into_response();
    }
    if proxy.network.fail_scene_check.load(Ordering::SeqCst) {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":"Unavailable"}))).into_response();
    }
    proxy.router.oneshot(request).await.expect("public tenor response")
}

async fn forward(State(proxy): State<TenorProxy>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 16_384).await.expect("admission request");
    let value: Value = serde_json::from_slice(&bytes).expect("admission JSON");
    proxy
        .network
        .submissions
        .lock()
        .expect("submissions")
        .push(value.clone());
    let fault = proxy.network.tenor_faults.lock().expect("tenor faults").pop_front();
    if let Some(status) = fault {
        return (status, Json(json!({"error":"Unavailable"}))).into_response();
    }
    if let Some(op) = proxy.network.failing_op.lock().expect("failing op").as_deref()
        && value.get("op").and_then(Value::as_str) == Some(op)
    {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":"Unavailable"}))).into_response();
    }
    if proxy.network.fail_tenor.load(Ordering::SeqCst) {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "Unavailable"}))).into_response();
    }
    let response = proxy
        .router
        .oneshot(Request::from_parts(parts, Body::from(bytes)))
        .await
        .expect("tenor response");
    if proxy.network.lose_tenor_response.swap(false, Ordering::SeqCst) {
        assert_eq!(response.status(), StatusCode::OK);
        return StatusCode::BAD_GATEWAY.into_response();
    }
    response
}

async fn serve(router: axum::Router) -> (String, JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let address = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("server");
    });
    (format!("http://{address}"), task)
}

struct Fixture {
    pool: PgPool,
    store: SessionStore,
    auth: Arc<auth::Server>,
    client: Arc<Client>,
    router: axum::Router,
    network: Arc<Network>,
    tenor: Handle,
    pds_url: String,
    tenor_url: String,
    cookie: String,
    pds_task: JoinHandle<()>,
    tenor_task: JoinHandle<()>,
}

impl Fixture {
    #[expect(
        clippy::too_many_lines,
        reason = "This fixture wires one real AppView, authenticated tenor shard, and controllable PDS boundary"
    )]
    async fn new(fail_pds: bool) -> Self {
        let pool = motet_testkit::services::database().await;
        MIGRATOR.run(&pool).await.expect("migrations");
        let key = generate_key(KeyType::K256Private).expect("author signing key");
        let network = Arc::new(Network {
            key,
            fail_pds: AtomicBool::new(fail_pds),
            lose_pds_response: AtomicBool::new(false),
            omit_pds_cid: AtomicBool::new(false),
            lag_pds_reads: AtomicBool::new(false),
            conflict_pds: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            fail_tenor: AtomicBool::new(false),
            lose_tenor_response: AtomicBool::new(false),
            controls_override: Mutex::new(None),
            next_tool_check: Mutex::new(None),
            fail_scene_check: AtomicBool::new(false),
            scene_replies: Mutex::new(VecDeque::new()),
            world_config: Mutex::new(None),
            scene_check_pause: Mutex::new(None),
            refresh_pause: Mutex::new(None),
            nonce_pause: Mutex::new(None),
            create_pause: Mutex::new(None),
            service_token_pause: Mutex::new(None),
            tenor_faults: Mutex::new(VecDeque::new()),
            failing_op: Mutex::new(None),
            visible: AtomicBool::new(false),
            writes: AtomicUsize::new(0),
            tokens: AtomicUsize::new(0),
            token_ids: Mutex::new(Vec::new()),
            records: Mutex::new(BTreeMap::new()),
            values: Mutex::new(BTreeMap::new()),
            submissions: Mutex::new(Vec::new()),
        });
        let (pds_url, pds_task) = serve(
            axum::Router::new()
                .route("/xrpc/com.atproto.repo.createRecord", post(write_record))
                .route("/xrpc/com.atproto.repo.putRecord", post(write_record))
                .route("/xrpc/com.atproto.repo.getRecord", get(get_record))
                .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
                .route("/oauth/token", post(refresh_token))
                .with_state(Arc::clone(&network)),
        )
        .await;
        let bucket: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let shard = Shard::open(bucket, "post-boundary", Arc::new(MasterKey::from_bytes(&[37; 32])))
            .await
            .expect("shard");
        let tenor = spawn(
            shard,
            Options {
                max_batch: 8,
                checkpoint_every: Duration::from_secs(3600),
            },
        );
        tenor
            .run(Initialize(WORLD, "world.motet.test"))
            .await
            .expect("writer")
            .expect("World setup");
        tenor
            .run(Initialize(OTHER_WORLD, "other.motet.test"))
            .await
            .expect("writer")
            .expect("second World setup");
        let identities: Arc<dyn IdentityResolver> = Arc::new(Directory(BTreeMap::from([
            (OWNER.into(), document(OWNER, &network.key)),
            (AUTHOR.into(), document(AUTHOR, &network.key)),
            (OTHER_AUTHOR.into(), document(OTHER_AUTHOR, &network.key)),
        ])));
        let fetcher = Fetcher::new(Policy::default().allow_private()).expect("network client");
        let hosting = Arc::new(
            Hosting::new(
                &"https://tenor.motet.test".parse().expect("tenor URL"),
                vec![".motet.test".into()],
                "https://plc.example".into(),
                fetcher.clone(),
                Vec::new(),
            )
            .expect("hosting"),
        );
        let audience = hosting.audience().to_owned();
        let authenticate = motet_xrpc::service_auth::authenticate(
            identities,
            Arc::new(move |aud| motet_tenor::api::accepts_audience(aud, &audience)),
        );
        let tenor_router = motet_tenor::api::router(
            Arc::new(motet_tenor::api::State {
                shard: tenor.clone(),
                records: AuthorRepo(Arc::clone(&network)),
                hosting,
            }),
            authenticate,
        )
        .expect("tenor router");
        let proxy = TenorProxy {
            router: tenor_router,
            network: Arc::clone(&network),
        };
        let (tenor_url, tenor_task) = serve(
            axum::Router::new()
                .route("/xrpc/com.atproto.repo.getRecord", get(public_record))
                .route(
                    "/xrpc/com.atproto.sync.getRepoStatus",
                    get(|State(proxy): State<TenorProxy>, request: Request| async move {
                        assert!(!request.headers().contains_key(header::AUTHORIZATION));
                        proxy.router.oneshot(request).await.expect("public World status")
                    }),
                )
                .route("/xrpc/at.motet.pilot.play.submitAdmission", post(forward))
                .route("/xrpc/at.motet.pilot.play.sceneTools", post(scene_tools::forward))
                .route("/xrpc/at.motet.pilot.play.manageWorld", post(scene_tools::forward))
                .route(
                    "/xrpc/at.motet.pilot.play.getSceneControls",
                    get(|State(proxy): State<TenorProxy>, request: Request| async move {
                        if let Some(value) = proxy
                            .network
                            .controls_override
                            .lock()
                            .expect("scene controls override")
                            .as_ref()
                        {
                            return Json(value).into_response();
                        }
                        proxy.router.oneshot(request).await.expect("scene controls")
                    }),
                )
                .with_state(proxy),
        )
        .await;
        let directory: Arc<dyn IdentityResolver> = Arc::new(Directory(
            [WORLD, OTHER_WORLD]
                .into_iter()
                .map(|world| {
                    let doc = serde_json::from_value(json!({"id":world, "service":[{
                        "id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":tenor_url,
                    }]}))
                    .expect("World DID document");
                    (world.into(), doc)
                })
                .chain([(
                    AUTHOR.into(),
                    serde_json::from_value(json!({"id":AUTHOR,"service":[{
                        "id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":pds_url
                    }]}))
                    .expect("author DID document"),
                )])
                .collect(),
        ));
        let client = Arc::new(
            Client::new(
                fetcher.clone(),
                Arc::clone(&directory),
                "https://tenor.example",
                "did:web:tenor.example",
            )
            .expect("tenor client"),
        );
        let files = tempfile::tempdir().expect("keys");
        let signing = files.path().join("signing");
        let sealing = files.path().join("sealing");
        std::fs::write(&signing, [1; 32]).expect("signing key");
        std::fs::write(&sealing, [2; 32]).expect("sealing key");
        let auth = auth::Server::new(
            pool.clone(),
            ORIGIN.into(),
            pds_url.clone(),
            &signing,
            &sealing,
            fetcher,
            directory,
        )
        .expect("OAuth server");
        let store = SessionStore::new(pool.clone(), [2; 32]);
        let grant = Grant {
            did: AUTHOR.into(),
            handle: "alice.example".into(),
            pds: pds_url.clone(),
            issuer: pds_url.clone(),
            token_endpoint: format!("{pds_url}/oauth/token"),
            revocation_endpoint: None,
            access_token: "access-private".into(),
            refresh_token: "refresh-private".into(),
            expires_at: Utc::now().timestamp() + 600,
            scope: concat!(
                "atproto repo:at.motet.pilot.post ",
                "rpc:at.motet.pilot.play.sceneTools?aud=* ",
                "rpc?lxm=at.motet.pilot.play.getSceneControls&lxm=at.motet.pilot.play.submitAdmission&aud=*"
            )
            .into(),
            dpop_private_key: vec![3; 32],
        };
        let cookie = store
            .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
            .await
            .expect("session");
        let anonymous: Authenticate = Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) }));
        let router = api::router(
            Arc::new(api::State {
                pool: pool.clone(),
                auth: Arc::clone(&auth),
                client: Arc::clone(&client),
            }),
            auth.authenticate(anonymous),
        )
        .expect("AppView router");
        Self {
            pool,
            store,
            auth,
            client,
            router,
            network,
            tenor,
            pds_url,
            tenor_url,
            cookie,
            pds_task,
            tenor_task,
        }
    }

    async fn fresh_author_session(&self) -> String {
        let existing = Grant {
            did: AUTHOR.into(),
            handle: "alice.example".into(),
            pds: self.pds_url.clone(),
            issuer: self.pds_url.clone(),
            token_endpoint: format!("{}/oauth/token", self.pds_url),
            revocation_endpoint: None,
            access_token: "fresh".into(),
            refresh_token: "fresh-refresh".into(),
            expires_at: Utc::now().timestamp() + 600,
            scope: "atproto".into(),
            dpop_private_key: vec![3; 32],
        };
        self.store
            .create_session(&existing, Utc::now() + ChronoDuration::hours(1))
            .await
            .expect("new session")
    }

    async fn expire_access_token(&mut self) {
        let mut grant = self
            .store
            .get_session::<Grant>(&self.cookie)
            .await
            .expect("read grant")
            .expect("grant")
            .grant;
        grant.expires_at = Utc::now().timestamp() - 1;
        self.cookie = self
            .store
            .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
            .await
            .expect("expired access token session");
    }

    fn post_request_as(cookie: &str, op: &str, body: &str) -> Request {
        Self::scene_post_request(cookie, op, body, SCENE)
    }

    fn scene_post_request(cookie: &str, op: &str, body: &str, scene: &str) -> Request {
        Self::create_request(cookie, &Self::post_input(op, body, WORLD, scene))
    }

    fn post_input(op: &str, body: &str, world: &str, scene: &str) -> Value {
        json!({"op":op,"world":world,"scene":scene,"body":body,"register":"in-character"})
    }

    fn create_request(cookie: &str, input: &Value) -> Request {
        Request::builder()
            .method("POST")
            .uri("/xrpc/at.motet.pilot.createPost")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, format!("__Host-motet_session={cookie}"))
            .body(Body::from(input.to_string()))
            .expect("request")
    }

    fn post_request_with(&self, op: &str, body: &str) -> Request {
        Self::post_request_as(&self.cookie, op, body)
    }

    fn post_request(&self) -> Request {
        self.post_request_with(&atproto_record::tid::Tid::new().to_string(), "Hello")
    }

    async fn post_with(&self, op: &str, body: &str) -> (StatusCode, Value) {
        self.post_in_world(WORLD, op, body).await
    }

    async fn post_in_world(&self, world: &str, op: &str, body: &str) -> (StatusCode, Value) {
        self.create_post(&Self::post_input(op, body, world, SCENE)).await
    }

    async fn create_post(&self, input: &Value) -> (StatusCode, Value) {
        self.request_json(Self::create_request(&self.cookie, input)).await
    }

    async fn request_json(&self, request: Request) -> (StatusCode, Value) {
        let response = self.router.clone().oneshot(request).await.expect("AppView response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024).await.expect("response body");
        (status, serde_json::from_slice(&body).expect("response JSON"))
    }

    async fn status(&self, uri: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .uri(format!("/xrpc/at.motet.pilot.getPostStatus?uri={uri}"))
            .header(header::COOKIE, format!("__Host-motet_session={}", self.cookie))
            .body(Body::empty())
            .expect("status request");
        self.request_json(request).await
    }

    async fn post(&self) -> (StatusCode, Value) {
        self.request_json(self.post_request()).await
    }

    fn worker(&self) -> (watch::Sender<bool>, JoinHandle<()>) {
        let (sender, receiver) = watch::channel(false);
        let task = tokio::spawn(outbox::run(
            self.pool.clone(),
            Arc::clone(&self.auth),
            Arc::clone(&self.client),
            receiver,
        ));
        (sender, task)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.pds_task.abort();
        self.tenor_task.abort();
    }
}

async fn wait_for(pool: &PgPool, state: &str, require_paused: bool) -> (String, Value, bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(row) = sqlx::query_as::<_, (String, Value, bool)>(
                "SELECT state, outcome, paused FROM service.outbox WHERE state = $1 AND (NOT $2 OR paused)",
            )
            .bind(state)
            .bind(require_paused)
            .fetch_optional(pool)
            .await
            .expect("outbox")
            {
                break row;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("outbox reached its expected state")
}

/// A stale tab must not publish as a replacement account or speak as another
/// player's character. Reject invalid operations before contacting either host.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn invalid_post_operations_are_rejected_before_publication() {
    let fixture = Fixture::new(false).await;
    let op = atproto_record::tid::Tid::new().to_string();
    let foreign = format!("at://{OTHER_AUTHOR}/at.motet.pilot.character/{op}");
    let roll = json!({"count":1,"sides":20,"modifier":0});
    for input in [
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"é".repeat(32_768) + "!","register":"in-character","roll":roll}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":" ","register":"in-character","roll":roll}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"","register":"out-of-character","roll":roll}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"Hello","register":"dice","roll":roll}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"Hello","register":{"in-character":null},"roll":roll}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character","roll":null}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character","rolls":[roll]}),
        json!({"op":op,"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character",
               "roll":{"count":1,"sides":20,"modifier":0,"faces":[20],"total":20}}),
        json!({"op":op,"author":OTHER_AUTHOR,"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character"}),
        json!({"op":op,"character":foreign,"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character"}),
        json!({"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character"}),
        json!({"op":uuid::Uuid::now_v7().to_string(),"world":WORLD,"scene":SCENE,"body":"Hello","register":"in-character"}),
    ] {
        let (status, answer) = fixture.create_post(&input).await;
        if input.get("author").is_some() {
            assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        } else {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            assert_eq!(answer["error"], "InvalidRequest");
        }
    }
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.network.tokens.load(Ordering::SeqCst), 0);
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("outbox");
    assert_eq!(jobs, 0);
}

/// A Space scene is not evidence that the author wants the public PDS to see
/// their draft. Refusing it only at tenor admission would disclose the prose.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn space_only_scene_never_enters_the_public_outbox_or_pds() {
    let fixture = Fixture::new(false).await;
    fixture
        .tenor
        .run(AddSpaceOnlyScene)
        .await
        .expect("writer")
        .expect("Space scene");
    let op = atproto_record::tid::Tid::new().to_string();
    let response = fixture
        .router
        .clone()
        .oneshot(Fixture::scene_post_request(
            &fixture.cookie,
            &op,
            "private prose",
            SPACE_ONLY_SCENE,
        ))
        .await
        .expect("AppView response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let other = json!({"$type":"at.motet.pilot.scene","title":"Public scene","state":"open",
        "cast":[OWNER,AUTHOR],"openedBy":OWNER,"createdAt":"2026-10-26T00:00:00Z"});
    let cid = atproto_dasl::cid::compute_cid(&atproto_dasl::to_vec_from_json(&other).expect("scene bytes"));
    let wrong = json!({"uri":format!("at://{WORLD}/at.motet.pilot.scene/{SCENE}"),"cid":cid.to_string(),"value":other});
    fixture
        .network
        .scene_replies
        .lock()
        .expect("scene replies")
        .push_back(Some((StatusCode::OK, wrong)));
    let response = fixture
        .router
        .clone()
        .oneshot(Fixture::scene_post_request(
            &fixture.cookie,
            &op,
            "private prose",
            SPACE_ONLY_SCENE,
        ))
        .await
        .expect("AppView response");
    assert_eq!(
        response.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "another public record is not proof"
    );
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("outbox");
    assert_eq!(jobs, 0, "even the local public outbox must not receive private prose");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

fn pause_at(
    slot: &Mutex<Option<SceneCheckPause>>,
) -> (tokio::sync::oneshot::Receiver<()>, tokio::sync::oneshot::Sender<()>) {
    let (reached, observed) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    *slot.lock().expect("request pause") = Some(SceneCheckPause { reached, resume });
    (observed, release)
}

async fn cutoff_pool(fixture: &Fixture) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*fixture.pool.connect_options()).clone())
        .await
        .expect("independent AppView database pool")
}

async fn cutoff_receipt(fixture: &Fixture, world: &str) -> StartedClosing {
    let head = repo::head(fixture.tenor.reader(), &Did::new(world))
        .await
        .expect("repo head")
        .expect("World repo");
    StartedClosing {
        world: Did::new(world),
        actor: Did::new(OWNER),
        op: atproto_record::tid::Tid::new().to_string(),
        expected_revision: 0,
        revision: 1,
        initial_public_cid: head.cid,
        initial_public_data: head.data,
        initial_public_rev: head.rev,
        publication_before: 0,
    }
}

async fn reached(boundary: tokio::sync::oneshot::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(8), boundary)
        .await
        .expect("request reaches boundary")
        .expect("PDS request reaches fixture");
}

async fn wait_for_lock(pool: &PgPool, statement: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() \
                   AND wait_event_type = 'Lock' AND query LIKE $1)",
            )
            .bind(statement)
            .fetch_one(pool)
            .await
            .expect("inspect the waiting connection");
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("writer waits for the competing transaction");
}

/// First close racing the first enqueue must win even when no gate row existed
/// and the delayed World proof says the scene remains in the public repo.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cutoff_first_close_rejects_delayed_public_enqueue() {
    let fixture = Fixture::new(false).await;
    let (checking, release) = pause_at(&fixture.network.scene_check_pause);
    let router = fixture.router.clone();
    let request = fixture.post_request();
    let post = tokio::spawn(async move { router.oneshot(request).await.expect("AppView response") });
    reached(checking).await;

    let independent = cutoff_pool(&fixture).await;
    let mut receipt = cutoff_receipt(&fixture, WORLD).await;
    assert_eq!(
        cutoff::close(&independent, &receipt).await.expect("close"),
        CloseResult::Closed
    );
    independent.close().await;
    let empty_archive = motet_appview::archive::Archive::new(Arc::new(InMemory::new()), "cutoff-rebuild");
    motet_appview::projection::rebuild(&fixture.pool, &empty_archive)
        .await
        .expect("rebuild projections");
    let restarted = cutoff_pool(&fixture).await;
    assert_eq!(
        cutoff::close(&restarted, &receipt).await.expect("idempotent close"),
        CloseResult::Replayed
    );
    receipt.initial_public_data = atproto_dasl::compute_cid_from_json(&json!({"different": "MST"})).expect("other CID");
    assert_eq!(
        cutoff::close(&restarted, &receipt).await.expect("conflicting close"),
        CloseResult::Conflict
    );

    release.send(()).expect("World still returns the exact public record");
    assert_eq!(post.await.expect("post handler").status(), StatusCode::CONFLICT);
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("outbox");
    assert_eq!(
        jobs, 0,
        "even the local public outbox must not receive the rejected draft"
    );
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

async fn post_at_refresh(fixture: &mut Fixture) -> (JoinHandle<Response>, tokio::sync::oneshot::Sender<()>) {
    fixture.expire_access_token().await;
    let (refreshing, release) = pause_at(&fixture.network.refresh_pause);
    let request = fixture.post_request();
    let router = fixture.router.clone();
    let post = tokio::spawn(async move { router.oneshot(request).await.expect("AppView response") });
    reached(refreshing).await;
    (post, release)
}

/// A close can commit while refresh is in flight. A prepared grant returned
/// after close is not permission to start any create request.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cutoff_during_grant_refresh_prevents_dispatch() {
    let mut fixture = Fixture::new(false).await;
    let (post, release) = post_at_refresh(&mut fixture).await;
    let independent = cutoff_pool(&fixture).await;
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), cutoff::close(&independent, &receipt))
            .await
            .expect("refresh must not hold the dispatch fence")
            .expect("close"),
        CloseResult::Closed
    );
    release.send(()).expect("supply the fresh grant after close");
    assert_eq!(post.await.expect("post handler").status(), StatusCode::CONFLICT);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

/// If a dispatch already won, a healthy separate closer cannot overtake its
/// nonce retry. Subsequent requests still cannot acquire send permission.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cutoff_waits_for_inflight_create_including_nonce_retry() {
    let fixture = Fixture::new(false).await;
    let (first_attempt, start_retry) = pause_at(&fixture.network.nonce_pause);
    let (retrying, finish) = pause_at(&fixture.network.create_pause);
    let (preparing_admission, release_token) = pause_at(&fixture.network.service_token_pause);
    let router = fixture.router.clone();
    let request = fixture.post_request();
    let post = tokio::spawn(async move { router.oneshot(request).await.expect("AppView response") });
    reached(first_attempt).await;
    let independent = cutoff_pool(&fixture).await;
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    let closing = tokio::spawn(async move { cutoff::close(&independent, &receipt).await.expect("close") });
    wait_for_lock(&fixture.pool, "INSERT INTO service.public_post_cutoff AS gate %").await;
    start_retry.send(()).expect("PDS challenges with a nonce");
    reached(retrying).await;
    assert!(
        !closing.is_finished(),
        "the retry is still part of the guarded dispatch"
    );
    finish.send(()).expect("PDS receives and finishes the retry");
    reached(preparing_admission).await;
    assert_eq!(closing.await.expect("closer"), CloseResult::Closed);
    release_token.send(()).expect("signed token arrives after close");
    let answer = post.await.expect("post handler");
    assert_eq!(answer.status(), StatusCode::OK);
    let answer: Value = serde_json::from_slice(&to_bytes(answer.into_body(), 4096).await.expect("body")).expect("JSON");
    assert_eq!(answer["status"], "failed", "public publication alone is not admission");
    assert_eq!(fixture.post().await.0, StatusCode::CONFLICT);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
    assert!(
        fixture.network.submissions.lock().expect("submissions").is_empty(),
        "closed local gate must not start admission"
    );
}

/// An old uncertain send can commit late, but after close only read-back may
/// prove it. It must not resend or fence the same author's next open World.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cutoff_reconciles_old_send_without_blocking_an_open_world() {
    let fixture = Fixture::new(true).await;
    let op = atproto_record::tid::Tid::new().to_string();
    assert_eq!(
        fixture.post_with(&op, "old public draft").await.0,
        StatusCode::BAD_GATEWAY
    );
    let pds_reads = fixture.network.reads.load(Ordering::SeqCst);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    assert_eq!(
        cutoff::close(&cutoff_pool(&fixture).await, &receipt)
            .await
            .expect("close"),
        CloseResult::Closed
    );
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    fixture.network.visible.store(true, Ordering::SeqCst);
    let (stop, worker) = fixture.worker();
    make_due(&fixture, &op).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.network.reads.load(Ordering::SeqCst) == pds_reads {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the independent worker rechecks the author's public PDS");
    assert_eq!(
        fixture.network.writes.load(Ordering::SeqCst),
        1,
        "absence is not permission to resend"
    );
    assert_eq!(
        fixture.post_with(&op, "changed private draft").await.0,
        StatusCode::BAD_REQUEST
    );
    let next = atproto_record::tid::Tid::new().to_string();
    let (status, admitted) = fixture.post_in_world(OTHER_WORLD, &next, "another World").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(admitted["status"], "admitted");
    let next_cutoff = cutoff_receipt(&fixture, OTHER_WORLD).await;
    cutoff::close(&cutoff_pool(&fixture).await, &next_cutoff)
        .await
        .expect("close the second World");
    assert_eq!(
        fixture.post_in_world(OTHER_WORLD, &next, "another World").await,
        (status, admitted)
    );
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);

    let (uri, cid) = late_commit(&fixture, &op).await;
    wait_for(&fixture.pool, "failed", false).await;
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    let (_, reconciled) = fixture.status(&uri).await;
    assert_eq!(reconciled["status"], "failed");
    assert_eq!(reconciled["cid"], cid);
    assert!(reconciled["reason"].as_str().expect("reason").contains("public PDS"));
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
    let submissions = fixture.network.submissions.lock().expect("submissions");
    assert_eq!(submissions.len(), 1);
    assert_eq!(submissions[0]["world"], OTHER_WORLD);
}

async fn late_commit(fixture: &Fixture, op: &str) -> (String, String) {
    let record: Value =
        sqlx::query_scalar("SELECT payload->'record' FROM service.outbox WHERE op_id = $1 AND state = 'queued'")
            .bind(op)
            .fetch_one(&fixture.pool)
            .await
            .expect("old send remains uncertain");
    let uri = format!("at://{AUTHOR}/at.motet.pilot.post/{op}");
    let cid = atproto_dasl::compute_cid_from_json(&record)
        .expect("record digest")
        .to_string();
    fixture
        .network
        .records
        .lock()
        .expect("records")
        .insert(uri.clone(), fetched(AUTHOR, cid.clone(), &record));
    fixture
        .network
        .values
        .lock()
        .expect("values")
        .insert(uri.clone(), record);
    make_due(fixture, op).await;
    (uri, cid)
}

async fn make_due(fixture: &Fixture, op: &str) {
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp() WHERE op_id = $1")
        .bind(op)
        .execute(&fixture.pool)
        .await
        .expect("make post retry due");
}

fn public_scene(state: &str, cast: &[&str]) -> Value {
    json!({"$type":"at.motet.pilot.scene","title":"A scene","state":state,
        "cast":cast,"openedBy":OWNER,"createdAt":"2026-10-26T00:00:00Z"})
}

fn scene_reply(value: &Value) -> (StatusCode, Value) {
    let cid = atproto_dasl::compute_cid_from_json(value).expect("scene CID");
    let uri = format!("at://{WORLD}/at.motet.pilot.scene/{SCENE}");
    let response = json!({"uri":uri,"cid":cid.to_string(),"value":value});
    (StatusCode::OK, response)
}

fn scene_with_role(op: &str) -> (StatusCode, Value) {
    let mut scene = public_scene("open", &[OWNER, AUTHOR, OTHER_AUTHOR]);
    let character = format!("at://{AUTHOR}/at.motet.pilot.character/{op}");
    scene
        .as_object_mut()
        .expect("public scene")
        .insert("characters".into(), json!([character]));
    scene_reply(&scene)
}

/// Even an ordinary post must recheck the scene after refreshing the grant.
/// Reusing the open cast from enqueue would send the prose to the public PDS.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn losing_scene_access_during_refresh_stops_plain_posts() {
    let mut fixture = Fixture::new(false).await;
    for changed in [
        public_scene("open", &[OWNER, OTHER_AUTHOR]),
        public_scene("closed", &[OWNER, AUTHOR, OTHER_AUTHOR]),
    ] {
        let (post, release) = post_at_refresh(&mut fixture).await;
        fixture
            .network
            .scene_replies
            .lock()
            .expect("scene replies")
            .push_back(Some(scene_reply(&changed)));
        release.send(()).expect("grant after scene change");
        assert_eq!(post.await.expect("post handler").status(), StatusCode::NOT_FOUND);
        assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    }
}

/// A role assigned after enqueue supersedes the earlier check. Even if the
/// role disappears, a retry of the cancelled draft must not publish it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_new_role_cancels_the_unsent_narration_permanently() {
    let fixture = Fixture::new(false).await;
    let op = atproto_record::tid::Tid::new().to_string();
    *fixture.network.scene_replies.lock().expect("scene replies") = VecDeque::from([None, Some(scene_with_role(&op))]);
    let cancelled = fixture.post_with(&op, "Hello").await;
    assert_eq!(cancelled.0, StatusCode::CONFLICT, "{}", cancelled.1);
    assert_eq!(cancelled.1["error"], "CharacterNotSent");
    assert_eq!(fixture.post_with(&op, "Hello").await, cancelled);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

async fn lose_create_then_change_cast(fixture: &Fixture, op: &str, reply: (StatusCode, Value)) -> (StatusCode, Value) {
    let uncertain = fixture.post_with(op, "Late").await;
    assert_eq!(uncertain.0, StatusCode::BAD_GATEWAY);
    assert_eq!(
        uncertain.1.get("error").and_then(Value::as_str),
        Some("UpstreamFailure")
    );
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    fixture.network.visible.store(true, Ordering::SeqCst);
    *fixture.network.scene_replies.lock().expect("scene replies") = VecDeque::from([Some(reply)]);
    make_due(fixture, op).await;
    assert_eq!(fixture.post_with(op, "Late").await, uncertain);
    uncertain
}

/// Removing a player stops new sends, even if they rejoin. A generic retry of
/// an uncertain create would publish their draft again instead of only reading it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn restoring_the_cast_does_not_restart_an_uncertain_create() {
    let fixture = Fixture::new(true).await;
    let op = atproto_record::tid::Tid::new().to_string();
    let removed = scene_reply(&public_scene("open", &[OWNER, OTHER_AUTHOR]));
    let uncertain = lose_create_then_change_cast(&fixture, &op, removed).await;
    make_due(&fixture, &op).await;
    assert_eq!(fixture.post_with(&op, "Late").await, uncertain);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);

    let (uri, cid) = late_commit(&fixture, &op).await;
    let (_, recovered) = fixture.post_with(&op, "Late").await;
    assert_eq!(recovered["uri"], uri);
    assert_eq!(recovered["cid"], cid);
    assert_eq!(recovered["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

/// A cast change must not let an uncertain create block other Worlds, or
/// turn a retry into a fresh send. A late commit must still reach admission
/// once, without jumping ahead of a submission already awaiting its retry.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_cast_change_after_an_uncertain_create_releases_the_queue_but_keeps_read_back() {
    let fixture = Fixture::new(true).await;
    let op = atproto_record::tid::Tid::new().to_string();
    let uncertain = lose_create_then_change_cast(&fixture, &op, scene_with_role(&op)).await;
    assert_eq!(fixture.post_with(&op, "Changed").await.0, StatusCode::BAD_REQUEST);

    // The original cast is back. The author still does not know if the PDS committed.
    make_due(&fixture, &op).await;
    assert_eq!(fixture.post_with(&op, "Late").await, uncertain);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
    let next = atproto_record::tid::Tid::new().to_string();
    let (_, admitted) = fixture.post_in_world(OTHER_WORLD, &next, "Another World").await;
    assert_eq!(admitted["status"], "admitted");

    let waiting = atproto_record::tid::Tid::new().to_string();
    fixture.network.fail_tenor.store(true, Ordering::SeqCst);
    assert_eq!(fixture.post_with(&waiting, "Waiting").await.1["status"], "pending");
    fixture.network.fail_tenor.store(false, Ordering::SeqCst);
    let (uri, cid) = late_commit(&fixture, &op).await;
    let (_, pending) = fixture.post_with(&op, "Late").await;
    assert_eq!(pending["uri"], uri);
    assert_eq!(pending["cid"], cid);
    assert_eq!(pending["status"], "pending");
    make_due(&fixture, &waiting).await;
    assert_eq!(fixture.post_with(&waiting, "Waiting").await.1["status"], "admitted");
    make_due(&fixture, &op).await;
    let recovered = fixture.post_with(&op, "Late").await;
    assert_eq!(recovered.1["uri"], uri);
    assert_eq!(recovered.1["cid"], cid);
    assert_eq!(recovered.1["status"], "admitted");
    assert_eq!(fixture.post_with(&op, "Late").await, recovered);
    assert_eq!(fixture.status(&uri).await, recovered);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 3);
    let submissions = fixture.network.submissions.lock().expect("submissions");
    assert_eq!(submissions.iter().filter(|call| call["op"] == op).count(), 1);
}

/// A post that gave up its position still obeys a later cutoff. Recovering
/// its exact pin must not let the worker submit a new public admission.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_cast_change_cannot_bypass_cutoff_when_a_late_create_appears() {
    let fixture = Fixture::new(false).await;
    fixture.network.lose_pds_response.store(true, Ordering::SeqCst);
    fixture.network.lag_pds_reads.store(true, Ordering::SeqCst);
    let op = atproto_record::tid::Tid::new().to_string();
    lose_create_then_change_cast(&fixture, &op, scene_with_role(&op)).await;
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    cutoff::close(&cutoff_pool(&fixture).await, &receipt)
        .await
        .expect("close");
    let uri = format!("at://{AUTHOR}/at.motet.pilot.post/{op}");
    let cid = fixture.network.records.lock().expect("records")[&uri]
        .cid
        .as_str()
        .to_owned();
    fixture.network.lag_pds_reads.store(false, Ordering::SeqCst);
    make_due(&fixture, &op).await;
    let (stop, worker) = fixture.worker();
    wait_for(&fixture.pool, "failed", false).await;
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");

    let recovered = fixture.post_with(&op, "Late").await;
    assert_eq!(recovered.1["uri"], uri);
    assert_eq!(recovered.1["cid"], cid);
    assert_eq!(recovered.1["status"], "failed");
    assert_eq!(fixture.status(&uri).await, recovered);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
}

/// Losing the scene check must delay the first send. Reporting a preflight
/// failure could prompt a second post while the worker retries the first.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn lost_scene_proof_delays_the_queued_post_until_recovery() {
    let fixture = Fixture::new(false).await;
    *fixture.network.scene_replies.lock().expect("scene replies") = VecDeque::from([
        None,
        Some((StatusCode::SERVICE_UNAVAILABLE, json!({"error":"Unavailable"}))),
    ]);
    let op = atproto_record::tid::Tid::new().to_string();
    let (status, answer) = fixture.post_with(&op, "Hello").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["error"], "PublicPostQueued");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    let state: (String, String, bool) = sqlx::query_as(
        "SELECT state, payload->>'stage', next_attempt_at > created_at + interval '1 second' FROM service.outbox",
    )
    .fetch_one(&fixture.pool)
    .await
    .expect("queued send");
    assert_eq!(state, ("queued".into(), "publish".into(), true));

    fixture.network.visible.store(true, Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("make retry due");
    let (stop, worker) = fixture.worker();
    let (_, receipt, _) = wait_for(&fixture.pool, "done", false).await;
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    assert_eq!(receipt["status"], "admitted");
    assert_eq!(fixture.post_with(&op, "Hello").await, (StatusCode::OK, receipt));
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

/// A recovered send must re-check its claim after waiting for the host. A
/// stale worker must not reach the PDS once this lease is available to others.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn expired_publish_claim_cannot_resend_after_scene_verification() {
    let fixture = Fixture::new(true).await;
    assert_eq!(fixture.post().await.0, StatusCode::BAD_GATEWAY);
    let writes = fixture.network.writes.load(Ordering::SeqCst);
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    let (reached, checking) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    *fixture.network.scene_check_pause.lock().expect("scene check pause") = Some(SceneCheckPause { reached, resume });
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("make a recovered create due");
    let (stop, worker) = fixture.worker();
    tokio::time::timeout(Duration::from_secs(10), checking)
        .await
        .expect("worker reaches authority check")
        .expect("test can observe the proof check");
    sqlx::query(
        "UPDATE service.outbox SET lease_until = clock_timestamp() - interval '1 second', \
         next_attempt_at = clock_timestamp() + interval '1 hour'",
    )
    .execute(&fixture.pool)
    .await
    .expect("expire the worker's claim without a replacement");
    stop.send(true).expect("stop worker after this attempt");
    release.send(()).expect("complete the public-scene proof");
    worker.await.expect("worker exits");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), writes);
    let stage: String = sqlx::query_scalar("SELECT payload->>'stage' FROM service.outbox WHERE state = 'queued'")
        .fetch_one(&fixture.pool)
        .await
        .expect("the live worker can still recover the original job");
    assert_eq!(stage, "publishing");
}

/// A lost browser response must not create a second record or admission when
/// the client retries; accepting changed content would silently misattribute it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_lost_appview_response_reuses_post_and_rejects_changed_content() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = atproto_record::tid::Tid::new().to_string();
    let response = fixture
        .router
        .clone()
        .oneshot(fixture.post_request_with(&op, "Hello"))
        .await
        .expect("AppView response");
    assert_eq!(response.status(), StatusCode::OK);
    drop(response);
    let uri = fixture
        .network
        .records
        .lock()
        .expect("records")
        .keys()
        .next()
        .expect("published record")
        .clone();
    assert_eq!(uri, format!("at://{AUTHOR}/at.motet.pilot.post/{op}"));
    let (status, original) = fixture.status(&uri).await;
    assert_eq!(status, StatusCode::OK, "{original}");
    assert_eq!(original["status"], "admitted");
    fixture.network.fail_scene_check.store(true, Ordering::SeqCst);
    let (status, retried) = fixture.post_with(&op, "Hello").await;
    assert_eq!(status, StatusCode::OK, "{retried}");
    assert_eq!(retried, original);
    let (status, conflict) = fixture.post_with(&op, "Changed").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{conflict}");
    assert_eq!(conflict["error"], "InvalidRequest");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.network.records.lock().expect("records").len(), 1);
    assert_eq!(fixture.network.submissions.lock().expect("submissions").len(), 1);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

/// Different authors may independently choose the same client operation.
/// Global deduplication would reject the second post or return the first author's URI.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn same_client_operation_is_isolated_by_author_through_admission() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let mut other_grant = fixture
        .store
        .get_session::<Grant>(&fixture.cookie)
        .await
        .expect("read session")
        .expect("live session")
        .grant;
    other_grant.did = OTHER_AUTHOR.into();
    other_grant.handle = "bob.example".into();
    other_grant.access_token = "other-access-private".into();
    let other_cookie = fixture
        .store
        .create_session(&other_grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .expect("other author session");
    let op = atproto_record::tid::Tid::new().to_string();
    let (status, first) = fixture.post_with(&op, "Alice's post").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "admitted");
    let response = fixture
        .router
        .clone()
        .oneshot(Fixture::post_request_as(&other_cookie, &op, "Bob's post"))
        .await
        .expect("other author's response");
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024).await.expect("response body");
    let second: Value = serde_json::from_slice(&body).expect("post response JSON");
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["status"], "admitted");
    let first_uri = first["uri"].as_str().expect("first URI");
    let second_uri = second["uri"].as_str().expect("second URI");
    assert_eq!(first_uri, format!("at://{AUTHOR}/at.motet.pilot.post/{op}"));
    assert_eq!(second_uri, format!("at://{OTHER_AUTHOR}/at.motet.pilot.post/{op}"));
    assert_ne!(first["cid"], second["cid"]);
    assert_eq!(fixture.network.records.lock().expect("records").len(), 2);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        2
    );
}

/// A create-only key can already belong to a different record. Blindly
/// accepting its read-back would admit content the author did not submit.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_existing_pds_key_with_different_content_is_never_admitted() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = atproto_record::tid::Tid::new().to_string();
    fixture.network.conflict_pds.store(true, Ordering::SeqCst);
    let (status, answer) = fixture.post_with(&op, "Different content").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["error"], "InvalidRequest");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert!(fixture.network.reads.load(Ordering::SeqCst) >= 1);
    assert_eq!(fixture.network.records.lock().expect("records").len(), 1);
    {
        let values = fixture.network.values.lock().expect("record values");
        assert_eq!(values.values().next().expect("existing value")["body"], "Already here");
    }
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        0
    );
}

/// A PDS may commit before dropping its response. Without deterministic
/// read-back, a retry can lose the post or publish a second record. Ignoring
/// dice in the outbox identity would let changed rolls claim this same receipt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_lost_pds_response_recovers_committed_record_by_key() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    fixture.network.lose_pds_response.store(true, Ordering::SeqCst);
    let op = atproto_record::tid::Tid::new().to_string();
    let mut input = Fixture::post_input(&op, "Hello", WORLD, SCENE);
    input["roll"] = json!({"count":2,"sides":6,"modifier":-3});
    let (status, answer) = fixture.create_post(&input).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], "admitted");
    let uri = answer["uri"].as_str().expect("post URI");
    assert_eq!(uri, format!("at://{AUTHOR}/at.motet.pilot.post/{op}"));
    assert!(fixture.network.records.lock().expect("records").contains_key(uri));
    assert!(fixture.network.reads.load(Ordering::SeqCst) >= 1);
    assert_eq!(fixture.network.records.lock().expect("records").len(), 1);
    assert_eq!(
        fixture.network.values.lock().expect("post values")[uri]["roll"],
        input["roll"]
    );
    assert!(answer.get("roll").is_none());
    let (_, retried) = fixture.create_post(&input).await;
    assert_eq!(retried, answer);
    input["roll"]["modifier"] = json!(3);
    assert_eq!(fixture.create_post(&input).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(fixture.post_with(&op, "Hello").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.network.submissions.lock().expect("submissions").len(), 1);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

const ADMISSION_OBSERVATION_INTERVAL: Duration = Duration::from_millis(50);

async fn advance_head_retry(pool: &PgPool, op: &str, failures: i32, advanced: &mut Option<i32>) {
    if *advanced == Some(failures) {
        return;
    }
    // Advance a backoff once per observed failure. Do not lock rows that
    // are already due: the worker skips locked rows before its idle poll.
    sqlx::query(
        "UPDATE service.outbox SET next_attempt_at = clock_timestamp() \
         WHERE account = $1 AND op_id = $2 AND admission_failures = $3 \
           AND state = 'queued' AND NOT paused AND lease_owner IS NULL \
           AND next_attempt_at > clock_timestamp()",
    )
    .bind(AUTHOR)
    .bind(op)
    .bind(failures)
    .execute(pool)
    .await
    .expect("make a future head retry due");
    *advanced = Some(failures);
}

/// The tenor can temporarily reject a valid token or be unavailable.
/// Treating its 401 as a revoked PDS session would pause the post forever.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_tenor_503_then_401_retries_with_fresh_tokens_without_pausing() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    *fixture.network.tenor_faults.lock().expect("faults") =
        VecDeque::from([StatusCode::SERVICE_UNAVAILABLE, StatusCode::UNAUTHORIZED]);
    let op = atproto_record::tid::Tid::new().to_string();
    let (_, initial) = fixture.post_with(&op, "Hello").await;
    assert_eq!(initial["status"], "pending");
    let (stop, worker) = fixture.worker();
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut advanced = None;
        loop {
            let (state, paused, failures): (String, bool, i32) =
                sqlx::query_as("SELECT state, paused, admission_failures FROM service.outbox")
                    .fetch_one(&fixture.pool)
                    .await
                    .expect("outbox");
            assert!(!paused, "tenor errors must not pause a usable PDS session");
            if state == "done" {
                break;
            }
            assert_eq!(state, "queued");
            advance_head_retry(&fixture.pool, &op, failures, &mut advanced).await;
            tokio::time::sleep(ADMISSION_OBSERVATION_INTERVAL).await;
        }
    })
    .await
    .expect("transient failures recover");
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    let (status, outcome) = fixture.status(initial["uri"].as_str().expect("post URI")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(outcome["status"], "admitted");
    assert_eq!(outcome["cid"], initial["cid"]);
    assert_distinct_tokens(&fixture.network);
    {
        let calls = fixture.network.submissions.lock().expect("submissions");
        assert_eq!(calls.len(), 3);
        assert!(calls.iter().all(|call| call == &calls[0]));
        drop(calls);
    }
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

/// A permanently unavailable admission cannot block subsequent posts forever.
/// The author must see a failure reason, not an endless pending status.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_exhausted_admission_exposes_reason_and_unblocks_next_post() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = atproto_record::tid::Tid::new().to_string();
    *fixture.network.failing_op.lock().expect("failing op") = Some(op.clone());
    let (_, first) = fixture.post_with(&op, "First").await;
    assert_eq!(first["status"], "pending");
    let (_, second) = fixture
        .post_with(&atproto_record::tid::Tid::new().to_string(), "Second")
        .await;
    assert_eq!(second["status"], "pending");
    let (stop, worker) = fixture.worker();
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut advanced = None;
        loop {
            let rows: Vec<(String, bool, i32)> =
                sqlx::query_as("SELECT state, paused, admission_failures FROM service.outbox ORDER BY sequence")
                    .fetch_all(&fixture.pool)
                    .await
                    .expect("outbox");
            let [(head, head_paused, failures), (next, next_paused, _)] = rows.as_slice() else {
                panic!("expected one queued head and its successor");
            };
            assert!(
                !head_paused && !next_paused,
                "tenor failures must not pause the session"
            );
            if head == "failed" && next == "done" {
                break;
            }
            if head == "queued" {
                advance_head_retry(&fixture.pool, &op, *failures, &mut advanced).await;
            }
            tokio::time::sleep(ADMISSION_OBSERVATION_INTERVAL).await;
        }
    })
    .await
    .expect("failed post releases the queue");
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    let (status, failed) = fixture.status(first["uri"].as_str().expect("first URI")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["cid"], first["cid"]);
    assert!(
        failed["reason"].as_str().is_some_and(|reason| !reason.is_empty()),
        "{failed}"
    );
    let (_, admitted) = fixture.status(second["uri"].as_str().expect("second URI")).await;
    assert_eq!(admitted["status"], "admitted");
    assert_eq!(admitted["cid"], second["cid"]);
    assert_distinct_tokens(&fixture.network);
    let failed_calls: Vec<_> = {
        let calls = fixture.network.submissions.lock().expect("submissions");
        calls.iter().filter(|call| call["op"] == op).cloned().collect()
    };
    assert_eq!(failed_calls.len(), 6, "the retry budget must be finite");
    assert!(failed_calls.iter().all(|call| call == &failed_calls[0]));
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

/// An uncertain PDS failure cannot cause a phantom admission or discard the
/// operation. It must recover after the PDS is available again.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_uncertain_pds_failure_waits_for_recovery_without_phantom_admission() {
    let fixture = Fixture::new(true).await;
    let (status, answer) = fixture.post().await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["error"], "UpstreamFailure");
    let (state, paused): (String, bool) = sqlx::query_as("SELECT state, paused FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("job state");
    assert_eq!(state, "queued");
    assert!(!paused);
    assert!(fixture.network.writes.load(Ordering::SeqCst) >= 1);
    assert!(fixture.network.records.lock().expect("records").is_empty());
    assert_eq!(fixture.network.tokens.load(Ordering::SeqCst), 0);
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
    let row: (Value, Option<Value>, Vec<u8>) =
        sqlx::query_as("SELECT payload, outcome, session_id FROM service.outbox")
            .fetch_one(&fixture.pool)
            .await
            .expect("job");
    assert!(!row.0.to_string().contains(&fixture.cookie));
    assert!(!format!("{:?}", row.1).contains(&fixture.cookie));
    assert_eq!(
        row.2.as_slice(),
        SessionRef::from_cookie(&fixture.cookie).expect("reference").as_bytes()
    );
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        0
    );
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    fixture.network.visible.store(true, Ordering::SeqCst);
    fixture.network.fail_scene_check.store(true, Ordering::SeqCst);
    let writes = fixture.network.writes.load(Ordering::SeqCst);
    let op_id: String =
        sqlx::query_scalar("UPDATE service.outbox SET next_attempt_at = clock_timestamp() RETURNING op_id")
            .fetch_one(&fixture.pool)
            .await
            .expect("make a guarded retry due");
    let (status, answer) = fixture.post_with(&op_id, "Hello").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), writes);
    let publication_stage: String =
        sqlx::query_scalar("SELECT payload->>'stage' FROM service.outbox WHERE state = 'queued'")
            .fetch_one(&fixture.pool)
            .await
            .expect("uncertainty is preserved");
    assert_eq!(publication_stage, "publishing");

    fixture.network.fail_scene_check.store(false, Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("make recovery due");
    let (stop, worker) = fixture.worker();
    let (_, outcome, paused) = wait_for(&fixture.pool, "done", false).await;
    assert!(!paused);
    assert_eq!(outcome["status"], "admitted");
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    assert_eq!(fixture.network.records.lock().expect("records").len(), 1);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

/// A busy cross-instance refresh lock is not a failed PDS write. The queued
/// post must wait without sending anything, then publish once the grant is
/// refreshed; otherwise ordinary session contention loses an author's post.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_busy_session_retries_the_unsubmitted_pds_write() {
    let mut fixture = Fixture::new(false).await;
    let mut grant = fixture
        .store
        .get_session::<Grant>(&fixture.cookie)
        .await
        .expect("read grant")
        .expect("live grant")
        .grant;
    grant.expires_at = Utc::now().timestamp() - 1;
    fixture.cookie = fixture
        .store
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .expect("expired access token session");
    let reference = SessionRef::from_cookie(&fixture.cookie).expect("session reference");
    let advisory_key: i64 = sqlx::query_scalar("SELECT advisory_key FROM service.oauth_session_locks WHERE id = $1")
        .bind(reference.as_bytes())
        .fetch_one(&fixture.pool)
        .await
        .expect("session lock key");
    let [first, second, third, fourth, fifth, sixth, seventh, eighth] = advisory_key.to_be_bytes();
    let mut lock = fixture.pool.begin().await.expect("lock transaction");
    sqlx::query("SELECT pg_advisory_xact_lock($1, $2)")
        .bind(i32::from_be_bytes([first, second, third, fourth]))
        .bind(i32::from_be_bytes([fifth, sixth, seventh, eighth]))
        .execute(&mut *lock)
        .await
        .expect("hold another instance's session lock");
    let request = fixture.post_request();
    let router = fixture.router.clone();
    let request_task = tokio::spawn(async move { router.oneshot(request).await.expect("AppView response") });
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            // Park the retry until this test's other instance refreshes the grant.
            let parked: Option<uuid::Uuid> = sqlx::query_scalar(
                "UPDATE service.outbox SET next_attempt_at = clock_timestamp() + interval '1 hour' \
                 WHERE state = 'queued' AND payload->>'stage' = 'publish' AND attempts > 0 \
                   AND lease_owner IS NULL RETURNING id",
            )
            .fetch_optional(&fixture.pool)
            .await
            .expect("park unpublished retry");
            if parked.is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("busy session rescheduled the post");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    assert!(fixture.network.submissions.lock().expect("submissions").is_empty());
    assert!(
        !request_task.is_finished(),
        "contention must not return a false PDS failure"
    );
    lock.commit().await.expect("release session lock");
    fixture
        .store
        .refresh_by_ref(&reference, 0, |mut grant: Grant| async move {
            grant.expires_at = Utc::now().timestamp() + 600;
            Ok::<_, ()>(grant)
        })
        .await
        .expect("other instance refreshes grant")
        .expect("session remains live");
    fixture.network.visible.store(true, Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("make retry due");
    let response = tokio::time::timeout(Duration::from_secs(10), request_task)
        .await
        .expect("post completes")
        .expect("request task");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.expect("body")).expect("post response");
    assert_eq!(body["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        1
    );
}

/// A verified nonmember receives a final refusal, not a pending retry. A 403
/// mistaken for a transient outage would otherwise block this account forever.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn removed_member_gets_forbidden_refusal_without_a_publication() {
    let fixture = Fixture::new(false).await;
    fixture
        .tenor
        .run(RemoveAuthor)
        .await
        .expect("writer")
        .expect("remove member");
    fixture.network.visible.store(true, Ordering::SeqCst);
    let (status, answer) = fixture.post().await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["status"], "refused");
    assert_eq!(answer["reason"], "Forbidden");
    let (_, outcome, paused) = wait_for(&fixture.pool, "done", false).await;
    assert_eq!(outcome, answer);
    assert!(!paused);
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        0
    );
}

/// An admission endpoint outage must not prevent later authorized PDS writes,
/// and recovery must submit admissions in posting order. Otherwise one pending post can stall or reorder
/// everything the author writes during the outage.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_tenor_outage_preserves_later_posts_and_admits_them_in_order() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    fixture.network.fail_tenor.store(true, Ordering::SeqCst);
    let (status, first) = fixture.post().await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "pending");
    let (status, second) = fixture.post().await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["status"], "pending");
    assert_ne!(first["uri"], second["uri"]);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
    {
        let calls = fixture.network.submissions.lock().expect("submissions");
        assert_eq!(calls.len(), 1, "the second admission cannot overtake the first");
        assert_eq!(calls[0]["post"]["uri"], first["uri"]);
    }
    let queued: Vec<(String, Value)> =
        sqlx::query_as("SELECT op_id, payload FROM service.outbox WHERE state = 'queued' ORDER BY sequence")
            .fetch_all(&fixture.pool)
            .await
            .expect("queued posts");
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0].1["uri"], first["uri"]);
    assert_eq!(queued[1].1["uri"], second["uri"]);
    fixture.network.fail_tenor.store(false, Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("make retries due");
    let (stop, worker) = fixture.worker();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM service.outbox WHERE state = 'done'")
                .fetch_one(&fixture.pool)
                .await
                .expect("finished jobs");
            if count == 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both admissions complete");
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    assert_distinct_tokens(&fixture.network);
    let outcomes: Vec<Value> = sqlx::query_scalar("SELECT outcome FROM service.outbox ORDER BY sequence")
        .fetch_all(&fixture.pool)
        .await
        .expect("outcomes");
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0]["status"], "admitted");
    assert_eq!(outcomes[1]["status"], "admitted");
    assert_eq!(outcomes[0]["uri"], first["uri"]);
    assert_eq!(outcomes[1]["uri"], second["uri"]);
    assert_eq!(outcomes[0]["epoch"], outcomes[1]["epoch"]);
    assert!(outcomes[0]["seq"].as_u64().expect("first place") < outcomes[1]["seq"].as_u64().expect("second place"));
    {
        let calls = fixture.network.submissions.lock().expect("submissions");
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0], calls[1], "the first retry keeps its exact operation");
        assert_eq!(calls[1]["op"], queued[0].0);
        assert_eq!(calls[2]["op"], queued[1].0);
        assert_eq!(calls[2]["post"]["uri"], second["uri"]);
        assert_eq!(calls[2]["post"]["cid"], second["cid"]);
    }
    assert_eq!(
        publication::drain(&fixture.tenor).await.expect("publication").published,
        2
    );
}

/// A lost admission response followed by lease takeover and restart must use
/// the same operation and exact post version; otherwise two World places can
/// be published for one author's post.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn fault_pending_then_lost_response_survives_takeover_and_admits_once() {
    let fixture = Fixture::new(false).await;
    let (status, first) = fixture.post().await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "pending");
    let original = fixture.network.submissions.lock().expect("submissions")[0].clone();
    assert_eq!(original["post"]["uri"], first["uri"]);
    assert_eq!(original["post"]["cid"], first["cid"]);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("due");
    let stale = outbox::claim(&fixture.pool, "crashed-worker", 1, Duration::from_secs(60))
        .await
        .expect("claim");
    assert_eq!(stale.len(), 1);
    fixture.network.visible.store(true, Ordering::SeqCst);
    let lost = reqwest::Client::new()
        .post(format!("{}/xrpc/{SUBMIT}", fixture.tenor_url))
        .bearer_auth(token(&fixture.network.key, AUTHOR, &format!("{WORLD}#motet_tenor"), SUBMIT).0)
        .json(&original)
        .send()
        .await
        .expect("admission reached tenor");
    assert_eq!(lost.status(), StatusCode::OK);
    let lost: Value = lost.json().await.expect("response");
    assert_eq!(lost["status"], "admitted");
    sqlx::query("UPDATE service.outbox SET lease_until = clock_timestamp() - interval '1 second'")
        .execute(&fixture.pool)
        .await
        .expect("expired lease");
    let (stop, worker) = fixture.worker();
    let (_, outcome, _) = wait_for(&fixture.pool, "done", false).await;
    assert_eq!(outcome["status"], "admitted");
    assert_eq!(outcome["uri"], first["uri"]);
    assert_eq!(outcome["cid"], first["cid"]);
    assert!(
        !outbox::finish(
            &fixture.pool,
            &stale[0],
            "crashed-worker",
            false,
            &json!({"status":"wrong"})
        )
        .await
        .expect("fencing")
    );
    stop.send(true).expect("stop worker");
    worker.await.expect("worker exits");
    assert_distinct_tokens(&fixture.network);
    {
        let submissions = fixture.network.submissions.lock().expect("submissions");
        assert_eq!(submissions.len(), 3);
        assert!(submissions.iter().all(|body| body == &original));
        drop(submissions);
    }
    let published = publication::drain(&fixture.tenor).await.expect("publication");
    assert_eq!(published.published, 1);
    assert_eq!(
        fixture
            .tenor
            .reader()
            .scan(
                &keys::repo_records(&Did::new(WORLD), Some("at.motet.pilot.admission")),
                None,
                usize::MAX
            )
            .await
            .expect("World admissions")
            .len(),
        1
    );
}

/// A delayed request can miss the fresh login's queue scan and leave a revoked
/// session at the head of the queue. Only the fresh browser may send the draft.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn sign_out_everywhere_fences_a_delayed_post_without_blocking_the_next_login() {
    let mut fixture = Fixture::new(false).await;
    let other_browser = fixture.fresh_author_session().await;
    let op = atproto_record::tid::Tid::new().to_string();
    let (checking, release) = pause_at(&fixture.network.scene_check_pause);
    let request = fixture.post_request_with(&op, "Hello");
    let router = fixture.router.clone();
    let delayed = tokio::spawn(async move { router.oneshot(request).await.expect("AppView response") });
    reached(checking).await;

    let logout = Request::post("/oauth/sign-out-everywhere")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, format!("__Host-motet_session={other_browser}"))
        .header("x-motet-account", AUTHOR)
        .body(Body::empty())
        .unwrap();
    let response = fixture.auth.router().oneshot(logout).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    fixture.cookie = fixture.fresh_author_session().await;
    let fresh = SessionRef::from_cookie(&fixture.cookie).unwrap();
    outbox::resume_account(&fixture.pool, AUTHOR, &fresh).await.unwrap();
    fixture.network.visible.store(true, Ordering::SeqCst);
    release.send(()).expect("scene response");
    assert_eq!(delayed.await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let queued: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM service.outbox WHERE account = $1)")
        .bind(AUTHOR)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert!(!queued, "a later sign-in must not publish the stale draft");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);

    // Older rows have no account lookup hint. The sealed grant still identifies the author.
    sqlx::query("UPDATE service.oauth_sessions SET account = NULL WHERE id = $1")
        .bind(fresh.as_bytes())
        .execute(&fixture.pool)
        .await
        .unwrap();
    let (status, post) = fixture.post_with(&op, "Hello").await;
    assert_eq!(status, StatusCode::OK, "{post}");
    assert_eq!(post["uri"], format!("at://{AUTHOR}/at.motet.pilot.post/{op}"));
    assert_eq!(post["status"], "admitted");
    assert_eq!(fixture.post().await.1["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
}

/// Sign-out must stop service-token use without losing an uncertain admission;
/// only a fresh session for the same DID can resume the queued operation.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn revoked_session_pauses_until_same_account_signs_in_again() {
    let fixture = Fixture::new(false).await;
    let (_, initial) = fixture.post().await;
    assert_eq!(initial["status"], "pending");
    let first_request = fixture.network.submissions.lock().expect("submissions")[0].clone();
    fixture.store.revoke(&fixture.cookie).await.expect("sign out");
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("due");
    let tokens_before = fixture.network.tokens.load(Ordering::SeqCst);
    let (stop, worker) = fixture.worker();
    let (state, _, paused) = wait_for(&fixture.pool, "queued", true).await;
    assert_eq!(state, "queued");
    assert!(paused);
    assert_eq!(fixture.network.tokens.load(Ordering::SeqCst), tokens_before);
    assert_eq!(
        outbox::claim(&fixture.pool, "other", 1, Duration::from_secs(60))
            .await
            .expect("claim"),
        [] as [outbox::Job; 0]
    );
    let old_reference = SessionRef::from_cookie(&fixture.cookie).expect("reference");
    assert!(
        fixture
            .store
            .get_session_by_ref::<Grant>(&old_reference)
            .await
            .expect("revoked lookup")
            .is_none()
    );
    outbox::resume_account(&fixture.pool, "did:web:other.example", &old_reference)
        .await
        .expect("other author");
    let paused: bool = sqlx::query_scalar("SELECT paused FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("paused");
    assert!(paused);
    let fresh_cookie = fixture.fresh_author_session().await;
    let fresh = SessionRef::from_cookie(&fresh_cookie).expect("reference");
    fixture.network.visible.store(true, Ordering::SeqCst);
    outbox::resume_account(&fixture.pool, AUTHOR, &fresh)
        .await
        .expect("same author");
    let (_, outcome, _) = wait_for(&fixture.pool, "done", false).await;
    assert_eq!(outcome["status"], "admitted");
    {
        let submissions = fixture.network.submissions.lock().expect("submissions");
        assert!(submissions.iter().all(|request| request == &first_request));
        drop(submissions);
    }
    stop.send(true).expect("stop");
    worker.await.expect("worker exits");
}

/// A lease owner may be reused after a restart. Its old attempt must not
/// complete the new lease or unblock a later write of the same account.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn expired_generation_cannot_finish_the_same_owners_new_lease() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    outbox::enqueue(&pool, AUTHOR, "first", "test", &json!({}))
        .await
        .expect("first");
    outbox::enqueue(&pool, AUTHOR, "second", "test", &json!({}))
        .await
        .expect("second");
    let first = outbox::claim(&pool, "worker", 1, Duration::from_secs(60))
        .await
        .expect("claim");
    assert_eq!(first.len(), 1);
    sqlx::query(
        "UPDATE service.outbox SET lease_until = clock_timestamp() - interval '1 second' WHERE op_id = 'first'",
    )
    .execute(&pool)
    .await
    .expect("expire lease");
    let replacement = outbox::claim(&pool, "worker", 1, Duration::from_secs(60))
        .await
        .expect("takeover");
    assert_eq!(replacement.len(), 1);
    assert_eq!(replacement[0].op_id, "first");
    assert!(
        !outbox::finish(&pool, &first[0], "worker", false, &json!({"status":"stale"}))
            .await
            .expect("stale finish")
    );
    assert_eq!(
        outbox::claim(&pool, "another-worker", 1, Duration::from_secs(60))
            .await
            .expect("blocked"),
        [] as [outbox::Job; 0]
    );
    assert!(
        outbox::finish(&pool, &replacement[0], "worker", false, &json!({"status":"done"}))
            .await
            .expect("current finish")
    );
    let next = outbox::claim(&pool, "another-worker", 1, Duration::from_secs(60))
        .await
        .expect("next");
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].op_id, "second");
}

async fn published_admission(fixture: &Fixture) -> motet_appview::event::RecordEvent {
    publication::drain(&fixture.tenor).await.expect("publish the admission");
    let reader = fixture.tenor.reader();
    let world = Did::new(WORLD);
    let prefix = keys::repo_records(&world, Some("at.motet.pilot.admission"));
    let entries = reader.scan(&prefix, None, 2).await.expect("scan published admissions");
    let [(path, cid)] = entries.as_slice() else {
        panic!("one published admission")
    };
    let suffix = path
        .strip_prefix(prefix.as_slice())
        .expect("scan returned an admission path");
    let rkey = std::str::from_utf8(suffix).expect("admission keys are ASCII");
    let raw = reader
        .get(&keys::block(&world, cid))
        .await
        .expect("read admission block")
        .expect("published admission has a block");
    let value = atproto_dasl::from_slice_to_json(&raw).expect("decode published admission");
    replies::record(WORLD, rkey, 2, value)
}

async fn edit_fixture() -> (Fixture, Value, Value) {
    use motet_appview::archive::Archive;
    use motet_appview::event::Event;
    use motet_appview::indexer::Indexer;

    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let key = atproto_record::tid::Tid::new().to_string();
    let mut input = Fixture::post_input(&key, "A door opnes", WORLD, SCENE);
    input
        .as_object_mut()
        .expect("post input")
        .insert("roll".into(), json!({"count":1,"sides":20,"modifier":0}));
    let (_, original) = fixture.create_post(&input).await;
    assert_eq!(
        original.get("status").and_then(Value::as_str),
        Some("admitted"),
        "{original}"
    );
    let uri = original.get("uri").and_then(Value::as_str).expect("admitted post URI");
    let post_cid = original.get("cid").and_then(Value::as_str).expect("admitted post CID");
    let record = fixture
        .network
        .values
        .lock()
        .expect("PDS records")
        .get(uri)
        .expect("admitted post exists on the PDS")
        .clone();
    let decision = published_admission(&fixture).await;
    let admission = json!({"uri":decision.uri(),"cid":decision.cid});
    let room = replies::record(
        WORLD,
        SCENE,
        1,
        json!({"$type":"at.motet.pilot.scene","title":"Outside","state":"open","cast":[AUTHOR,OTHER_AUTHOR]}),
    );
    let post = replies::record(AUTHOR, &key, 1, record.clone());
    let archive = Archive::new(Arc::new(InMemory::new()), "edits");
    let mut indexer = Indexer::start(fixture.pool.clone(), &archive)
        .await
        .expect("start indexer");
    indexer
        .ingest(&[Event::Record(room), Event::Record(post), Event::Record(decision)])
        .await
        .expect("index the admitted post");
    let edit = json!({"world":WORLD,"scene":SCENE,"op":atproto_record::tid::Tid::new().to_string(),"actor":AUTHOR,
        "body":"A door opens", "post":{"uri":uri,"cid":post_cid},"previousAdmission":admission});
    (fixture, edit, record)
}

async fn edit_post(fixture: &Fixture, input: &Value, actor: &str) -> (StatusCode, Value) {
    let request = Request::post("/xrpc/at.motet.pilot.editPost")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, format!("__Host-motet_session={}", fixture.cookie))
        .header("x-motet-account", actor)
        .body(Body::from(input.to_string()))
        .expect("valid edit request");
    fixture.request_json(request).await
}

/// A concurrent change can win after we read the base. A definitive
/// rejection must not leave the author's next post behind a missing base.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn losing_the_first_swap_to_a_delete_or_edit_releases_the_next_post() {
    for deleted in [true, false] {
        let (fixture, edit, mut other) = edit_fixture().await;
        let network = &fixture.network;
        let uri = edit["post"]["uri"].as_str().unwrap();
        let (writing, release) = pause_at(&network.create_pause);
        let change = async {
            reached(writing).await;
            if deleted {
                network.records.lock().unwrap().remove(uri);
                network.values.lock().unwrap().remove(uri);
            } else {
                other["body"] = json!("Another correction");
                let cid = atproto_dasl::compute_cid_from_json(&other).unwrap().to_string();
                network
                    .records
                    .lock()
                    .unwrap()
                    .insert(uri.into(), fetched(AUTHOR, cid, &other));
                network.values.lock().unwrap().insert(uri.into(), other);
            }
            release.send(()).unwrap();
        };
        let (refusal, ()) = tokio::join!(edit_post(&fixture, &edit, AUTHOR), change);
        assert_eq!(refusal.0, StatusCode::CONFLICT);
        assert_eq!(refusal.1["error"], "EditUnavailable");
        assert_eq!(edit_post(&fixture, &edit, AUTHOR).await, refusal);
        if deleted {
            let request = Request::post("/xrpc/at.motet.pilot.removeAccountRecord")
                .header(header::ORIGIN, ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("__Host-motet_session={}", fixture.cookie))
                .header("x-motet-account", AUTHOR)
                .body(Body::from(edit["post"].to_string()))
                .unwrap();
            assert_eq!(
                fixture.request_json(request).await,
                (StatusCode::OK, json!(edit["post"]))
            );
        }
        assert_eq!(fixture.post().await.1["status"], "admitted");
        assert_eq!(network.writes.load(Ordering::SeqCst), 3);
    }
}

/// A replica can miss the first commit and show the old base on retry.
/// Losing that second swap must not erase the first attempt's receipt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn losing_a_later_swap_still_recovers_the_original_commit() {
    let (fixture, edit, original) = edit_fixture().await;
    let network = &fixture.network;
    let uri = edit["post"]["uri"].as_str().unwrap();
    let op = edit["op"].as_str().unwrap();
    let first = network.records.lock().unwrap()[uri].clone();
    let (writing, release) = pause_at(&network.create_pause);
    let lose_reply = async {
        reached(writing).await;
        network.lose_pds_response.store(true, Ordering::SeqCst);
        network.lag_pds_reads.store(true, Ordering::SeqCst);
        release.send(()).unwrap();
    };
    let (uncertain, ()) = tokio::join!(edit_post(&fixture, &edit, AUTHOR), lose_reply);
    assert_eq!(uncertain.0, StatusCode::BAD_GATEWAY);
    let committed = network.records.lock().unwrap().insert(uri.into(), first).unwrap();
    let value = network.values.lock().unwrap().insert(uri.into(), original).unwrap();
    let cid = committed.cid.as_str().to_owned();
    network.lag_pds_reads.store(false, Ordering::SeqCst);
    make_due(&fixture, op).await;
    let (retrying, release) = pause_at(&network.create_pause);
    let caught_up = async {
        reached(retrying).await;
        network.records.lock().unwrap().insert(uri.into(), committed);
        network.values.lock().unwrap().insert(uri.into(), value);
        release.send(()).unwrap();
    };
    let (retry, ()) = tokio::join!(edit_post(&fixture, &edit, AUTHOR), caught_up);
    assert_eq!(retry, uncertain);
    assert_eq!(fixture.post().await.1["status"], "admitted");
    make_due(&fixture, op).await;
    let (_, receipt) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(receipt["status"], "admitted");
    assert_eq!(receipt["cid"], cid);
    assert_eq!(network.writes.load(Ordering::SeqCst), 4);
}

/// Revocation before the host capability check is not an admission failure.
/// The original author can still finish the same edit after signing back in.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn revoked_edit_pauses_before_support_check_without_spending_an_admission_retry() {
    let (mut fixture, edit, _) = edit_fixture().await;
    fixture.network.fail_tenor.store(true, Ordering::SeqCst);
    let (_, pending) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(pending["status"], "pending");
    let grant = fixture
        .store
        .get_session::<Grant>(&fixture.cookie)
        .await
        .unwrap()
        .unwrap()
        .grant;
    fixture.store.revoke(&fixture.cookie).await.unwrap();
    let op = edit["op"].as_str().unwrap();
    make_due(&fixture, op).await;
    let (stop, worker) = fixture.worker();
    wait_for(&fixture.pool, "queued", true).await;
    stop.send(true).unwrap();
    worker.await.unwrap();
    let failures: i32 = sqlx::query_scalar("SELECT admission_failures FROM service.outbox WHERE op_id = $1")
        .bind(op)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(failures, 1);
    fixture.cookie = fixture
        .store
        .create_session(&grant, Utc::now() + ChronoDuration::hours(1))
        .await
        .unwrap();
    let session = SessionRef::from_cookie(&fixture.cookie).unwrap();
    outbox::resume_account(&fixture.pool, AUTHOR, &session).await.unwrap();
    fixture.network.fail_tenor.store(false, Ordering::SeqCst);
    let (_, receipt) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(receipt["status"], "admitted");
    assert_eq!(receipt["cid"], pending["cid"]);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
}

/// A lost update followed by an unavailable tenor must not create another
/// record, reroll the dice or forget the predecessor on admission retry.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn retrying_an_edit_keeps_the_place_and_the_exact_predecessor() {
    let (fixture, mut edit, original) = edit_fixture().await;
    let network = &fixture.network;
    let uri = edit["post"]["uri"].as_str().unwrap();
    assert_eq!(
        edit_post(&fixture, &edit, OTHER_AUTHOR).await.0,
        StatusCode::UNAUTHORIZED
    );
    network.lose_pds_response.store(true, Ordering::SeqCst);
    network.fail_tenor.store(true, Ordering::SeqCst);
    let (_, pending) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(pending["status"], "pending", "{pending}");
    assert_eq!(pending["uri"], uri);
    assert_ne!(pending["cid"], edit["post"]["cid"]);
    let replacement = network.values.lock().unwrap()[uri].clone();
    assert_eq!(replacement["body"], edit["body"]);
    assert_eq!(replacement["createdAt"], original["createdAt"]);
    assert!(replacement.get("roll").is_none());
    assert_eq!(replacement["previousAdmission"], edit["previousAdmission"]);
    network.fail_tenor.store(false, Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .unwrap();
    let (_, receipt) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(receipt["status"], "admitted", "{receipt}");
    assert_eq!(receipt["epoch"], 1);
    assert_eq!(receipt["seq"], 0);
    assert_eq!(receipt["cid"], pending["cid"]);
    assert_eq!(edit_post(&fixture, &edit, AUTHOR).await.1, receipt);
    edit["body"] = json!("A different intent");
    assert_eq!(edit_post(&fixture, &edit, AUTHOR).await.0, StatusCode::BAD_REQUEST);
    // The projection still names the old version. A fresh op must compare
    // against the author's actual record, never overwrite the new prose.
    edit["op"] = json!(atproto_record::tid::Tid::new().to_string());
    assert_eq!(edit_post(&fixture, &edit, AUTHOR).await.0, StatusCode::CONFLICT);
    assert_eq!(network.writes.load(Ordering::SeqCst), 2);
    let submissions = network.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 3);
    assert_eq!(submissions[1], submissions[2]);
    assert_eq!(submissions[1]["replaces"], edit["post"]["cid"]);
    assert_eq!(submissions[1]["previousPost"], original);
    assert_eq!(submissions[1]["previousAdmission"], edit["previousAdmission"]);
}

/// The member check made before enqueue is not a lasting permission. The
/// scene's public cast can still list an author after World membership ends.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn removing_the_author_during_an_edit_keeps_the_reviewed_prose() {
    let (fixture, edit, original) = edit_fixture().await;
    let (reading, release) = pause_at(&fixture.network.scene_check_pause);
    let remove = async {
        reached(reading).await;
        fixture.tenor.run(RemoveAuthor).await.unwrap().unwrap();
        release.send(()).expect("scene reply");
    };
    let ((status, _), ()) = tokio::join!(edit_post(&fixture, &edit, AUTHOR), remove);
    assert!(matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN));
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture.network.values.lock().unwrap()[edit["post"]["uri"].as_str().unwrap()],
        original
    );
}
