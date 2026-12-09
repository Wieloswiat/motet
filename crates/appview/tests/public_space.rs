//! Public profile sync crosses the real tenor's credential, signature and MAC boundary.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use atproto_dasl::{BlockStorage as _, Cid};
use atproto_identity::key::to_public;
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_record::datetime::Datetime;
use atproto_space::space_repo::OpAction;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use motet_appview::archive::Archive;
use motet_appview::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use motet_appview::indexer::Indexer;
use motet_appview::{MIGRATOR, projection, public_space};
use motet_net::{Fetcher, Policy};
use motet_rules::Did;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::shard::{Handle, Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::{self, ProfileInput, SpaceError, SpaceWrite, http};
use motet_tenor::store::keys;
use motet_tenor::world::{Status, WorldInfo};
use motet_xrpc::server::Service;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Mutex;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const OWNER: &str = "did:plc:oooooooooooooooooooooooo";
const PROFILE: &str = "group.opensocial.profile";
const DECLARATION: &str = "group.opensocial.declaration";

struct Initialize {
    endpoint: String,
    public: bool,
}

impl Op for Initialize {
    type Output = Document;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Document, SpaceError> {
        let world = Did::new(WORLD);
        txn.begin_world(world.clone(), 1).expect("fresh fixture World");
        let signing = txn.generate_key(&world, Purpose::Signing).expect("World signing key");
        let kem = txn.generate_key(&world, Purpose::Kem).expect("World KEM key");
        let signing = to_public(&signing).expect("public signing key").to_string();
        let kem = to_public(&kem).expect("public KEM key").to_string();
        let document: Document = serde_json::from_value(json!({
            "id": WORLD,
            "verificationMethod": [
                {"id": format!("{WORLD}#atproto"), "type": "Multikey", "controller": WORLD,
                 "publicKeyMultibase": signing.strip_prefix("did:key:").expect("multibase signing key")},
                {"id": format!("{WORLD}#atproto_kem"), "type": "Multikey", "controller": WORLD,
                 "publicKeyMultibase": kem.strip_prefix("did:key:").expect("multibase KEM key")}
            ],
            "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": self.endpoint}]
        }))?;
        let info = WorldInfo {
            did: world.clone(),
            owner: Did::new(OWNER),
            handle: "world.test".into(),
            epoch: 1,
            status: Status::Active,
            created: Datetime::now().into_string(),
            document: document.clone(),
        };
        txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
        motet_tenor::repo::genesis(txn, &world).await?;
        spaces::bootstrap(
            txn,
            &world,
            &Did::new(OWNER),
            ProfileInput {
                display_name: Some(
                    if self.public {
                        "First public name"
                    } else {
                        "Never public secret"
                    }
                    .into(),
                ),
                public: self.public,
                ..ProfileInput::default()
            },
        )
        .await?;
        Ok(document)
    }
}

struct Write(Vec<SpaceWrite>);

impl Op for Write {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let meta = spaces::world_space(&Did::new(WORLD), spaces::META)?;
        spaces::write_as_world(txn, &meta, self.0).await?;
        Ok(())
    }
}

struct Directory(Document);

#[async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, subject: &str) -> anyhow::Result<Document> {
        anyhow::ensure!(subject == self.0.id, "unexpected DID");
        Ok(self.0.clone())
    }
}

#[derive(Default)]
struct CallCounts {
    credentials: AtomicUsize,
    commits: AtomicUsize,
    records: AtomicUsize,
}

impl CallCounts {
    fn record_path(&self, path: &str) {
        match path {
            "/xrpc/com.atproto.space.authorizeSpaceSync" => {
                self.credentials.fetch_add(1, Ordering::SeqCst);
            }
            "/xrpc/com.atproto.space.getLatestCommit" => {
                self.commits.fetch_add(1, Ordering::SeqCst);
            }
            "/xrpc/com.atproto.space.getRecord" => {
                self.records.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }

    fn take(&self) -> (usize, usize, usize) {
        (
            self.credentials.swap(0, Ordering::SeqCst),
            self.commits.swap(0, Ordering::SeqCst),
            self.records.swap(0, Ordering::SeqCst),
        )
    }
}

struct ReplaceCredentialExpiry {
    jti: String,
    claims: atproto_space::credential::SpaceCredential,
}

impl Op for ReplaceCredentialExpiry {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        let meta = spaces::world_space(&world, spaces::META)?;
        let ledger_key = keys::space_credential(&meta.to_string(), &world, &self.jti);
        let raw = txn.get(&ledger_key).await?.expect("minted credential exists");
        let mut issued: spaces::credentials::IssuedCredential =
            serde_json::from_slice(&raw).expect("decode IssuedCredential");
        let old_exp = issued.claims.exp;
        txn.delete(keys::space_credential_expiry(
            old_exp.saturating_add(spaces::credentials::REVOCATION_RETENTION_SECS),
            &ledger_key,
        ));
        issued.claims = self.claims;
        txn.put(
            keys::space_credential_expiry(
                issued
                    .claims
                    .exp
                    .saturating_add(spaces::credentials::REVOCATION_RETENTION_SECS),
                &ledger_key,
            ),
            ledger_key.clone().into(),
        );
        txn.put(
            ledger_key,
            serde_json::to_vec(&issued).expect("encode IssuedCredential").into(),
        );
        Ok(())
    }
}

async fn rewrite_near_expiry_credential(handle: &Handle, response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.expect("credential body");
    let body_json: Value = serde_json::from_slice(&bytes).expect("credential JSON");
    let token = body_json
        .get("credential")
        .and_then(Value::as_str)
        .expect("credential string");
    let world = Did::new(WORLD);
    let signing = handle
        .reader()
        .key(&world, Purpose::Signing)
        .await
        .expect("read signing key")
        .expect("signing key");
    let public = to_public(&signing).expect("public signing key");
    let meta = spaces::world_space(&world, spaces::META).expect("meta Space");
    let mut claims = atproto_space::credential::verify_space_credential(token, WORLD, &meta, &public)
        .expect("verify minted credential");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
    claims.iat = now.saturating_sub(590);
    claims.exp = now + 10;
    let rewritten = atproto_space::credential::sign_compact_jws(
        &json!({"typ": "atproto-space-credential+jwt", "alg": "ES256K", "kid": "#atproto"}),
        &claims,
        &signing,
    )
    .expect("sign near-expiry credential");
    handle
        .run(ReplaceCredentialExpiry {
            jti: claims.jti.clone(),
            claims,
        })
        .await
        .expect("submit expiry replacement")
        .expect("replace credential claims");
    parts.headers.remove("content-length");
    Response::from_parts(
        parts,
        Body::from(serde_json::to_vec(&json!({"credential": rewritten})).expect("serialize JSON")),
    )
}

async fn corrupt_record_response(mode: u8, mut response: Response) -> Response {
    match mode {
        1 => {
            response.headers_mut().remove(atproto_space::mac::SIGNATURE_HEADER);
        }
        2 => {
            let (mut parts, body) = response.into_parts();
            let bytes = to_bytes(body, 4 * 1024 * 1024)
                .await
                .expect("record response fits fixture limit");
            let mut record: Value = serde_json::from_slice(&bytes).expect("record response is JSON");
            *record
                .get_mut("value")
                .and_then(|value| value.get_mut("displayName"))
                .expect("profile has a display name") = "Forged name".into();
            parts.headers.remove("content-length");
            response = Response::from_parts(
                parts,
                Body::from(serde_json::to_vec(&record).expect("forged record serializes")),
            );
        }
        _ => {}
    }
    response
}

struct Fixture {
    store: Arc<dyn object_store::ObjectStore>,
    handle: Handle,
    client: public_space::Client,
    counts: Arc<CallCounts>,
    corruption: Arc<AtomicU8>,
    near_expiry_mint: Arc<AtomicBool>,
    mutate_on_record: Arc<AtomicBool>,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn new(public: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind tenor HTTP");
        let endpoint = format!("http://{}", listener.local_addr().expect("local address"));
        let store: Arc<dyn object_store::ObjectStore> = Arc::new(InMemory::new());
        let shard = Shard::open(
            Arc::clone(&store),
            "space-fixture",
            Arc::new(MasterKey::from_bytes(&[47; 32])),
        )
        .await
        .expect("open tenor shard");
        let handle = spawn(
            shard,
            Options {
                max_batch: 8,
                checkpoint_every: Duration::from_secs(3600),
            },
        );
        let document = handle
            .run(Initialize { endpoint, public })
            .await
            .expect("submit World bootstrap")
            .expect("bootstrap World");
        let resolver: Arc<dyn IdentityResolver> = Arc::new(Directory(document));
        let fetcher = Fetcher::new(Policy::default().allow_private()).expect("fixture network policy");
        let state = Arc::new(http::State {
            shard: handle.clone(),
            resolver: Arc::clone(&resolver),
            fetcher: fetcher.clone(),
        });
        let auth = motet_xrpc::service_auth::authenticate(Arc::clone(&resolver), Arc::new(|aud| aud == WORLD));
        let counts = Arc::new(CallCounts::default());
        let corruption = Arc::new(AtomicU8::new(0));
        let near_expiry_mint = Arc::new(AtomicBool::new(false));
        let mutate_on_record = Arc::new(AtomicBool::new(false));
        let middleware_counts = Arc::clone(&counts);
        let middleware_corruption = Arc::clone(&corruption);
        let middleware_near_expiry = Arc::clone(&near_expiry_mint);
        let middleware_mutate = Arc::clone(&mutate_on_record);
        let middleware_handle = handle.clone();
        let router = http::register(Service::new(http::authenticate(auth, Arc::clone(&state))), &state)
            .into_router(())
            .expect("Space methods registered")
            .layer(axum::middleware::from_fn(http::credential_read_headers))
            .layer(axum::middleware::from_fn(move |request: Request, next: Next| {
                let counts = Arc::clone(&middleware_counts);
                let corruption = Arc::clone(&middleware_corruption);
                let near_expiry = Arc::clone(&middleware_near_expiry);
                let mutate = Arc::clone(&middleware_mutate);
                let handle = middleware_handle.clone();
                async move {
                    let path = request.uri().path().to_owned();
                    counts.record_path(&path);
                    let is_record = path == "/xrpc/com.atproto.space.getRecord";
                    let is_credential = path == "/xrpc/com.atproto.space.authorizeSpaceSync";
                    let mut response = next.run(request).await;
                    if is_record && response.status().is_success() && mutate.load(Ordering::SeqCst) {
                        let mut write = SpaceWrite::create(
                            PROFILE,
                            "self",
                            &json!({"displayName": "Concurrent edit", "joinPolicy": "invite"}),
                        )
                        .expect("profile encodes");
                        write.action = OpAction::Update;
                        handle
                            .run(Write(vec![write]))
                            .await
                            .expect("submit concurrent write")
                            .expect("apply concurrent write");
                    }
                    if is_credential && response.status().is_success() && near_expiry.load(Ordering::SeqCst) {
                        response = rewrite_near_expiry_credential(&handle, response).await;
                    }
                    if is_record && response.status().is_success() {
                        response = corrupt_record_response(corruption.load(Ordering::SeqCst), response).await;
                    }
                    response
                }
            }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.expect("tenor HTTP server") });
        let client = public_space::Client::new(fetcher, resolver);
        Self {
            store,
            handle,
            client,
            counts,
            corruption,
            near_expiry_mint,
            mutate_on_record,
            server,
        }
    }

    async fn write(&self, mut write: SpaceWrite, action: OpAction) {
        write.action = action;
        self.handle
            .run(Write(vec![write]))
            .await
            .expect("submit Space write")
            .expect("write Space record");
    }

    async fn rename(&self, name: &str) {
        let write = SpaceWrite::create(PROFILE, "self", &json!({"displayName": name, "joinPolicy": "invite"}))
            .expect("profile encodes");
        self.write(write, OpAction::Update).await;
    }

    async fn set_public(&self, public: bool) {
        let write = SpaceWrite::create(
            "group.opensocial.access",
            "self",
            &json!({"public": public, "grants": [{"role": "owner", "scopes": ["space:*?collection=*"]}]}),
        )
        .expect("access record encodes");
        self.write(write, OpAction::Update).await;
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn name(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT display_name FROM projection.worlds WHERE did = $1")
        .bind(WORLD)
        .fetch_optional(pool)
        .await
        .expect("query projected World name")
        .flatten()
}

async fn archived(archive: &Archive) -> Vec<Event> {
    archive
        .read_from(0)
        .await
        .expect("read archived events")
        .into_iter()
        .flat_map(|(_, events)| events)
        .collect()
}

// A public Motet scene identifies a World but does not declare any Space public.
async fn deliver_public_scene(indexer: &Arc<Mutex<Indexer>>, rev: String) {
    indexer
        .lock()
        .await
        .ingest(&[Event::Record(RecordEvent {
            did: WORLD.into(),
            rev,
            collection: "at.motet.pilot.scene".into(),
            rkey: "room".into(),
            action: Action::Create,
            cid: Some("scene".into()),
            record: Some(json!({"$type": "at.motet.pilot.scene", "title": "Public scene"})),
        })])
        .await
        .expect("ingest the World’s public scene");
}

// Tap supplies these facts from the public repo. Read the declaration and its
// CID from the real bootstrap rather than constructing a parallel fixture.
async fn deliver_declaration(indexer: &Arc<Mutex<Indexer>>, fixture: &Fixture) {
    let world = Did::new(WORLD);
    let reader = fixture.handle.reader();
    let rev = motet_tenor::repo::head(reader, &world)
        .await
        .expect("read public repo head")
        .expect("World has a repo head")
        .rev
        .to_string();
    let index = reader
        .get(&keys::repo_record(&world, DECLARATION, "self"))
        .await
        .expect("read declaration index");
    let (action, cid, record) = if let Some(index) = index {
        let cid = Cid::from_bytes(&index).expect("declaration index has a CID");
        let bytes = reader
            .blocks(&world)
            .get(&cid)
            .await
            .expect("read declaration block")
            .expect("declaration block exists");
        (
            Action::Create,
            Some(cid.to_string()),
            Some(atproto_dasl::from_slice_to_json(&bytes).expect("declaration is DRISL")),
        )
    } else {
        (Action::Delete, None, None)
    };
    indexer
        .lock()
        .await
        .ingest(&[Event::Record(RecordEvent {
            did: WORLD.into(),
            rev,
            collection: DECLARATION.into(),
            rkey: "self".into(),
            action,
            cid,
            record,
        })])
        .await
        .expect("archive declaration");
}

/// Reopening a formerly private Space must not archive its old private names;
/// a stale declaration or a skipped signature/MAC would leak or lose metadata.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn only_current_public_profiles_are_archived_and_rebuild_to_the_same_name() {
    let fixture = Fixture::new(true).await;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "appview-archive");
    let indexer = Arc::new(Mutex::new(Indexer::start(pool.clone(), &archive).await.unwrap()));
    deliver_declaration(&indexer, &fixture).await;

    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await.as_deref(), Some("First public name"));
    let _ = fixture.counts.take();
    let before = archived(&archive).await.len();
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(
        fixture.counts.take(),
        (0, 1, 0),
        "idle sync reuses its credential and stops after getLatestCommit"
    );
    assert_eq!(
        archived(&archive).await.len(),
        before,
        "unchanged polls do not grow the archive"
    );

    fixture.rename("Renamed public World").await;
    // A network intermediary that drops the host MAC or tampers with the
    // value must not change the name or append an unverified archive record.
    for corruption in [1, 2] {
        fixture.corruption.store(corruption, Ordering::SeqCst);
        public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
        assert_eq!(name(&pool).await.as_deref(), Some("First public name"));
        assert_eq!(archived(&archive).await.len(), before);
    }
    fixture.corruption.store(0, Ordering::SeqCst);
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await.as_deref(), Some("Renamed public World"));

    fixture.set_public(false).await;
    fixture.rename("Private draft one").await;
    fixture.rename("Private draft two").await;
    let before = archived(&archive).await.len();
    // Tap's public declaration deletion has not arrived yet. The tenor must
    // refuse the anonymous mint rather than disclose the private profile.
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(archived(&archive).await.len(), before);
    assert_eq!(name(&pool).await.as_deref(), Some("Renamed public World"));
    deliver_declaration(&indexer, &fixture).await;
    assert_eq!(
        name(&pool).await,
        None,
        "the declaration deletion immediately hides the public name"
    );
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(
        name(&pool).await,
        None,
        "replay also hides the private World's former name"
    );

    fixture.rename("New public name").await;
    fixture.set_public(true).await;
    deliver_declaration(&indexer, &fixture).await;
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await.as_deref(), Some("New public name"));
    let events = archived(&archive).await;
    let text = serde_json::to_string(&events).unwrap();
    assert!(!text.contains("Private draft one") && !text.contains("Private draft two"));
    assert!(text.contains("New public name"));
    let live: Vec<Value> = sqlx::query_scalar("SELECT to_jsonb(r) FROM projection.space_records r ORDER BY space, did")
        .fetch_all(&pool)
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let rebuilt: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(r) FROM projection.space_records r ORDER BY space, did")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(rebuilt, live);
    assert_eq!(name(&pool).await.as_deref(), Some("New public name"));

    let delete = SpaceWrite {
        action: OpAction::Delete,
        collection: PROFILE.into(),
        rkey: "self".into(),
        value: None,
        swap: None,
    };
    fixture.write(delete, OpAction::Delete).await;
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await, None, "a public profile deletion removes its name");
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(name(&pool).await, None, "replay retains the deletion");
}

// Use the tenor as a signed Space repo, not as a beta group host. Keep
// transport access public even when the published group policy turns private:
// an unexpired credential must not make new private text publishable.
struct BetaMetadata {
    create: bool,
    public: bool,
    name: &'static str,
}

impl Op for BetaMetadata {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let meta = spaces::world_space(&Did::new(WORLD), "org.atgrp.meta")?;
        if self.create {
            let access = serde_json::from_value(json!({"public": true, "grants": []}))?;
            spaces::create(txn, &meta, access, false).await?;
        }
        let policy = json!({"policy": {"$type": "org.atgrp.policy", "grants": [], "publicRead": self.public}});
        let mut writes = vec![
            SpaceWrite::create("com.atproto.space.policy", "self", &policy)?,
            SpaceWrite::create("org.atgrp.about", "self", &json!({"displayName": self.name}))?,
        ];
        if !self.create {
            for write in &mut writes {
                write.action = OpAction::Update;
            }
        }
        spaces::write_as_world(txn, &meta, writes).await?;
        Ok(())
    }
}

/// The empty beta marker neither identifies a Motet World nor grants public
/// access. A legacy join or a reader trusting its old credential could lose
/// the new name, duplicate the World, or archive a private edit.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn beta_group_discovery_archives_only_the_public_about_of_a_world() {
    let fixture = Fixture::new(true).await;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "beta-group-archive");
    let indexer = Arc::new(Mutex::new(Indexer::start(pool.clone(), &archive).await.unwrap()));
    let declaration = "org.atgrp.declaration";
    indexer
        .lock()
        .await
        .ingest(&[Event::Record(RecordEvent {
            did: WORLD.into(),
            rev: "3l22222222222".into(),
            collection: declaration.into(),
            rkey: "self".into(),
            action: Action::Create,
            cid: Some("group".into()),
            record: Some(json!({"$type": declaration})),
        })])
        .await
        .unwrap();
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(fixture.counts.take(), (0, 0, 0), "do not crawl unrelated groups");

    deliver_public_scene(&indexer, "3l22222222223".into()).await;
    for (create, public, title) in [(true, true, "Beta name"), (false, false, "Private edit")] {
        fixture
            .handle
            .run(BetaMetadata {
                create,
                public,
                name: title,
            })
            .await
            .unwrap()
            .unwrap();
        public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
        let names: Vec<Option<String>> =
            sqlx::query_scalar("SELECT display_name FROM projection.worlds WHERE did = $1")
                .bind(WORLD)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(names, [public.then(|| "Beta name".to_owned())]);
        if create {
            // A legacy declaration arriving later must not displace beta metadata.
            deliver_declaration(&indexer, &fixture).await;
        }
    }
    let events = archived(&archive).await;
    assert!(!serde_json::to_string(&events).unwrap().contains("Private edit"));
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(name(&pool).await, None, "replay keeps the old public name hidden");
}

/// Space sync has no account lifecycle stream of its own. A cached grant or
/// replayed declaration must not keep an inactive World's profile visible.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn tap_deactivation_stops_public_world_reads_even_with_a_live_space_credential() {
    let fixture = Fixture::new(true).await;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "deactivated-world");
    let indexer = Arc::new(Mutex::new(Indexer::start(pool.clone(), &archive).await.unwrap()));
    deliver_declaration(&indexer, &fixture).await;
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await.as_deref(), Some("First public name"));
    fixture.counts.take();

    indexer
        .lock()
        .await
        .ingest(&[Event::Account {
            did: WORLD.into(),
            active: false,
            status: Some("deactivated".into()),
        }])
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    let worlds: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projection.worlds WHERE did = $1")
        .bind(WORLD)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(worlds, 0, "an inactive World cannot be looked up");
    assert_eq!(fixture.counts.take(), (0, 0, 0), "no signed reads or anonymous mints");
}

/// An old declaration and snapshot still serve the same name after replay, but a
/// new-form deletion must hide it. Split keys would keep a stale name visible;
/// rewriting the declaration would leave its CID pointing at different content.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn legacy_archive_uses_canonical_space_without_rewriting_records() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "legacy-space-archive");
    let old_space = format!("at://{WORLD}/space/group.opensocial.meta/self");
    let space = format!("at:space/{WORLD}/group.opensocial.meta/self");
    let cid = |value| {
        let bytes = atproto_dasl::to_vec_from_json(value).expect("fixture encodes as DRISL");
        atproto_dasl::cid::compute_cid(&bytes).to_string()
    };
    let declaration = json!({"$type": DECLARATION, "meta": old_space});
    let declaration_cid = cid(&declaration);
    let profile = json!({"$type": PROFILE, "displayName": "First name", "joinPolicy": "invite"});
    let old_profile = SpaceRecordEvent {
        space: old_space,
        did: WORLD.into(),
        rev: "3l22222222222".into(),
        collection: PROFILE.into(),
        rkey: "self".into(),
        action: Action::Create,
        cid: Some(cid(&profile)),
        record: Some(profile),
    };
    archive
        .writer()
        .await
        .unwrap()
        .append(&[
            Event::Record(RecordEvent {
                did: WORLD.into(),
                rev: "3l22222222222".into(),
                collection: DECLARATION.into(),
                rkey: "self".into(),
                action: Action::Create,
                cid: Some(declaration_cid.clone()),
                record: Some(declaration.clone()),
            }),
            Event::SpaceRecord(old_profile.clone()),
        ])
        .await
        .unwrap();

    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    assert_eq!(name(&pool).await.as_deref(), Some("First name"));
    let declared: (String, Value, String) = sqlx::query_as(
        "SELECT r.cid, r.record, m.space FROM projection.records r \
         JOIN projection.public_world_meta m USING (did) WHERE r.collection = $1",
    )
    .bind(DECLARATION)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(declared, (declaration_cid, declaration, space.clone()));

    let delete = SpaceRecordEvent {
        space,
        rev: "3l22222222223".into(),
        action: Action::Delete,
        cid: None,
        record: None,
        ..old_profile.clone()
    };
    indexer
        .ingest(&[Event::SpaceRecord(delete), Event::SpaceRecord(old_profile)])
        .await
        .unwrap();
    assert_eq!(name(&pool).await, None);
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(name(&pool).await, None, "replayed tombstone still hides the old name");
}

/// A public scene does not authorize a private World's meta Space. Catches
/// treating scene discovery as permission to fetch or archive its profile.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn a_public_scene_never_exposes_a_private_only_world_profile() {
    let fixture = Fixture::new(false).await;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "private-world-archive");
    let indexer = Arc::new(Mutex::new(Indexer::start(pool.clone(), &archive).await.unwrap()));
    let world = Did::new(WORLD);
    let reader = fixture.handle.reader();
    assert!(
        reader
            .get(&keys::repo_record(&world, DECLARATION, "self"))
            .await
            .unwrap()
            .is_none()
    );
    let rev = motet_tenor::repo::head(reader, &world)
        .await
        .unwrap()
        .unwrap()
        .rev
        .to_string();
    deliver_public_scene(&indexer, rev).await;
    public_space::sync(&indexer, &pool, &fixture.client).await.unwrap();
    assert_eq!(name(&pool).await, None);
    let events = archived(&archive).await;
    assert!(events.iter().all(|event| !matches!(event, Event::SpaceRecord(_))));
    assert!(!serde_json::to_string(&events).unwrap().contains("Never public secret"));
}

fn snapshot_name(snapshot: &public_space::Snapshot) -> Option<&str> {
    snapshot
        .record
        .as_ref()
        .and_then(|(_, value)| value.get("displayName"))
        .and_then(Value::as_str)
}

/// Idle public-profile polls reuse a valid Space credential and stop after
/// getLatestCommit when the revision has not advanced, while still verifying
/// before == after whenever getRecord runs. Catches minting a new credential on
/// every tick, fetching unchanged profiles, or dropping the torn-read check.
#[tokio::test]
async fn unchanged_polls_reuse_credentials_skip_record_fetches_and_reject_torn_reads() {
    use futures::TryStreamExt as _;

    let fixture = Fixture::new(true).await;
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META)
        .expect("meta Space")
        .to_string();
    let _ = fixture.counts.take();

    let first = fixture
        .client
        .snapshot(WORLD, &meta, None)
        .await
        .expect("initial snapshot")
        .expect("initial profile changed");
    assert_eq!(snapshot_name(&first), Some("First public name"));
    assert_eq!(fixture.counts.take(), (1, 2, 1));

    let objects_before_idle = fixture
        .store
        .list(None)
        .try_collect::<Vec<_>>()
        .await
        .expect("list shard store")
        .len();
    for _ in 0..3 {
        assert_eq!(
            fixture
                .client
                .snapshot(WORLD, &meta, Some(&first.rev))
                .await
                .expect("idle snapshot"),
            None
        );
    }
    assert_eq!(
        fixture.counts.take(),
        (0, 3, 0),
        "idle polls neither re-mint credentials nor read records or a second commit"
    );
    let objects_after_idle = fixture
        .store
        .list(None)
        .try_collect::<Vec<_>>()
        .await
        .expect("list shard store after idle")
        .len();
    assert_eq!(
        objects_after_idle, objects_before_idle,
        "idle polls write no new S3 log segments or SlateDB objects"
    );

    fixture.rename("Second public name").await;
    let _ = fixture.counts.take();
    let second = fixture
        .client
        .snapshot(WORLD, &meta, Some(&first.rev))
        .await
        .expect("updated snapshot")
        .expect("updated profile");
    assert_eq!(snapshot_name(&second), Some("Second public name"));
    assert_eq!(
        fixture.counts.take(),
        (0, 2, 1),
        "changed revision reuses cached credential and verifies before == after"
    );

    fixture.rename("Torn read start").await;
    fixture.mutate_on_record.store(true, Ordering::SeqCst);
    let _ = fixture.counts.take();
    assert!(
        fixture.client.snapshot(WORLD, &meta, Some(&second.rev)).await.is_err(),
        "before == after check rejects concurrent Space writes"
    );
    fixture.mutate_on_record.store(false, Ordering::SeqCst);
    let settled = fixture
        .client
        .snapshot(WORLD, &meta, Some(&second.rev))
        .await
        .expect("settled snapshot")
        .expect("settled profile");
    assert_eq!(snapshot_name(&settled), Some("Concurrent edit"));
}

/// Revoked and near-expired cached Space credentials refresh transparently when
/// the Space is public, and evict cleanly when it becomes private. Catches
/// retaining a revoked JTI across polls or waiting for hard expiry to refresh.
#[tokio::test]
async fn revoked_or_near_expired_cached_credentials_refresh_without_dropping_public_reads() {
    let fixture = Fixture::new(true).await;
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META)
        .expect("meta Space")
        .to_string();
    let initial = fixture
        .client
        .snapshot(WORLD, &meta, None)
        .await
        .expect("initial snapshot")
        .expect("initial profile");

    fixture.set_public(false).await;
    fixture.rename("Reopened public name").await;
    fixture.set_public(true).await;
    let _ = fixture.counts.take();
    let reopened = fixture
        .client
        .snapshot(WORLD, &meta, Some(&initial.rev))
        .await
        .expect("revoked cached credential refreshes when Space is public")
        .expect("reopened profile");
    assert_eq!(snapshot_name(&reopened), Some("Reopened public name"));
    assert_eq!(
        fixture.counts.take(),
        (1, 3, 1),
        "first commit gets 401 on revoked JTI, then one fresh mint and clean two-commit read"
    );

    fixture.set_public(false).await;
    let _ = fixture.counts.take();
    assert!(
        fixture
            .client
            .snapshot(WORLD, &meta, Some(&reopened.rev))
            .await
            .is_err()
    );
    assert_eq!(fixture.counts.take(), (1, 1, 0));
    assert!(
        fixture
            .client
            .snapshot(WORLD, &meta, Some(&reopened.rev))
            .await
            .is_err()
    );
    assert_eq!(
        fixture.counts.take(),
        (1, 0, 0),
        "evicted credential is not retried before minting"
    );

    fixture.set_public(true).await;
    fixture.near_expiry_mint.store(true, Ordering::SeqCst);
    let _ = fixture.counts.take();
    let republished = fixture
        .client
        .snapshot(WORLD, &meta, Some(&reopened.rev))
        .await
        .expect("near-expiry credential still serves its immediate read")
        .expect("access changes advance the Space commit revision");
    assert_eq!(fixture.counts.take(), (1, 2, 1));
    fixture.near_expiry_mint.store(false, Ordering::SeqCst);
    assert_eq!(
        fixture
            .client
            .snapshot(WORLD, &meta, Some(&republished.rev))
            .await
            .expect("proactive refresh before expiry"),
        None
    );
    assert_eq!(
        fixture.counts.take(),
        (1, 1, 0),
        "near-expired grant refreshes before sending an expired read"
    );
    assert_eq!(
        fixture
            .client
            .snapshot(WORLD, &meta, Some(&republished.rev))
            .await
            .expect("refreshed full-TTL grant stays cached"),
        None
    );
    assert_eq!(fixture.counts.take(), (0, 1, 0));
}
