//! Join two sealed AppView sessions to the real tenor's authorization boundary.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use atproto_oauth::workflow::OAuthClient;
use atproto_record::datetime::Datetime;
use atproto_space::credential::create_delegation_token;
use atproto_space::space_repo::OpAction;
use atproto_space::{RecordUri, sync::SerializedRecord};
use axum::extract::{Query, Request, State};
use axum::middleware::Next;
use axum::response::IntoResponse as _;
use axum::{Json, Router, routing::get};
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_tenor_checkreaderaccess::NSID;
use motet_lexicons::group_opensocial_access::Access as AccessRecord;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::{
    at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing, at_motet_pilot_post::Post,
    at_motet_pilot_scene::Scene,
};
use motet_net::Policy;
use motet_rules::Did;
use motet_spaces::SpaceId;
use motet_tenor::api;
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::pds::Pds;
use motet_tenor::scenes::{OpenInput, OpenMembersScene};
use motet_tenor::shard::{Handle, Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::credentials::{self, MintRequest, authorize_sync, prepare_mint};
use motet_tenor::spaces::{self, ProfileInput, SpaceError, SpaceWrite};
use motet_tenor::world::{Status, WorldInfo, bootstrap_members_only};
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use super::roster::directory::{Directory as SceneDirectory, Page as DirectoryPage, ResultPage};
use super::*;
use crate::MIGRATOR;
use crate::archive::{
    Archive,
    private::{PrivateStore, SnapshotHead},
};
use crate::auth::pds::Grant;
use crate::auth::store::SessionStore;
use crate::indexer::{AuthorRetentionBudget, Indexer, PrivateIngestScope};
use crate::private_spaces::access::{PrivateResponse, SpaceGeneration};
use crate::private_spaces::snapshot::verified_fixture;
use crate::projection::{self, private_scene};

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const ALICE: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const BOB: &str = "did:plc:cccccccccccccccccccccccc";
const BODY: &[u8] = b"members-only scene content";

fn document(did: &str, key: &KeyData, endpoint: &str, world: bool) -> Document {
    let key = to_public(key).expect("derive fixture public key").to_string();
    let mut services =
        vec![json!({"id": PDS_SERVICE, "type": "AtprotoPersonalDataServer", "serviceEndpoint": endpoint})];
    if world {
        services.push(json!({"id": TENOR_SERVICE, "type": "MotetTenor", "serviceEndpoint": endpoint}));
    }
    serde_json::from_value(json!({
        "id": did,
        "verificationMethod": [{
            "id": format!("{did}#atproto"), "type": "Multikey", "controller": did,
            "publicKeyMultibase": key.strip_prefix("did:key:").expect("did:key encoding"),
        }],
        "service": services,
    }))
    .expect("fixture DID document")
}

struct Directory(BTreeMap<&'static str, Document>);

#[async_trait::async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        self.0
            .get(did)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown fixture DID"))
    }
}

struct JoinWorld {
    endpoint: String,
    join_alice: bool,
}

impl Op for JoinWorld {
    type Output = Document;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let world = Did::new(WORLD);
        let bob = Did::new(BOB);
        let signing = txn.generate_key(&world, Purpose::Signing).expect("World signer");
        let kem = txn.generate_key(&world, Purpose::Kem).expect("World KEM");
        let mut document = document(WORLD, &signing, &self.endpoint, true);
        let public = to_public(&kem).expect("World KEM public key").to_string();
        document.verification_method.push(
            serde_json::from_value(json!({
                "id": format!("{WORLD}#atproto_kem"), "type": "Multikey", "controller": WORLD,
                "publicKeyMultibase": public.strip_prefix("did:key:").expect("World KEM multikey"),
            }))
            .expect("fixture World KEM method"),
        );
        bootstrap_members_only(
            txn,
            &WorldInfo {
                did: world.clone(),
                handle: "example.test".into(),
                owner: bob,
                epoch: 1,
                status: Status::Active,
                created: Datetime::now().into_string(),
                document: document.clone(),
            },
            ProfileInput::default(),
        )
        .await?;
        if self.join_alice {
            JoinAlice.run(txn).await?;
        }
        Ok(document)
    }
}

struct JoinAlice;

impl Op for JoinAlice {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        let joined = Membership {
            member: ALICE.into(),
            roles: vec![spaces::WORLD_MEMBER_ROLE.into()],
            created_at: Datetime::now().into_string(),
            extra: serde_json::Map::new(),
        };
        spaces::write_as_world(
            txn,
            &spaces::world_space(&world, spaces::MEMBERS)?,
            vec![SpaceWrite::create(Membership::NSID, ALICE, &joined)?],
        )
        .await?;
        Ok(())
    }
}

struct RemoveAlice;

impl Op for RemoveAlice {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        spaces::write_as_world(
            txn,
            &spaces::world_space(&Did::new(WORLD), spaces::MEMBERS)?,
            vec![SpaceWrite {
                action: OpAction::Delete,
                collection: Membership::NSID.into(),
                rkey: ALICE.into(),
                value: None,
                swap: None,
            }],
        )
        .await?;
        Ok(())
    }
}

struct PlayerPds {
    signers: BTreeMap<&'static str, KeyData>,
    wrong_issuer: AtomicBool,
}

/// The fixture replaces only the personal PDS: the actual reader verdict is
/// obtained from the tenor, which verifies these signatures against DID keys.
async fn service_token(
    State(pds): State<Arc<PlayerPds>>,
    Query(query): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> impl axum::response::IntoResponse {
    let did = match headers.get("authorization").and_then(|header| header.to_str().ok()) {
        Some("DPoP alice-fixture") if !pds.wrong_issuer.load(Ordering::SeqCst) => ALICE,
        Some("DPoP alice-fixture" | "DPoP bob-fixture") => BOB,
        _ => panic!("the reader's own PDS OAuth grant is required"),
    };
    assert!(headers.contains_key("dpop"));
    let audience = query.get("aud").expect("service audience");
    let method = query.get("lxm").expect("service method");
    assert_eq!(audience, &format!("{WORLD}{TENOR_SERVICE}"));
    assert_eq!(method, NSID);
    let now = u64::try_from(Utc::now().timestamp()).expect("Unix seconds");
    let exp = query
        .get("exp")
        .expect("bounded token expiry")
        .parse()
        .expect("Unix expiry");
    let mut claims = Claims::new(JoseClaims {
        issuer: Some(did.into()),
        audience: Some(audience.clone()),
        issued_at: Some(now),
        expiration: Some(exp),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), method.as_str().into());
    let key = pds.signers.get(did).expect("member signer");
    let header = Header::try_from(key.clone()).expect("JWT key");
    (
        [("DPoP-Nonce", "fixture-nonce")],
        Json(json!({"token": mint(key, &header, &claims).expect("sign member service token")})),
    )
}

struct Running(JoinHandle<()>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn listen() -> (String, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind fixture service");
    (
        format!("http://{}", listener.local_addr().expect("service address")),
        listener,
    )
}

fn serve(listener: TcpListener, router: Router) -> Running {
    Running(tokio::spawn(async move {
        axum::serve(listener, router).await.expect("fixture serves HTTP");
    }))
}

async fn session(store: &SessionStore, did: &str, endpoint: &str, access_token: &str) -> SessionRef {
    let cookie = session_cookie(store, did, endpoint, access_token).await;
    SessionRef::from_cookie(&cookie).expect("sealed fixture session")
}

async fn session_cookie(store: &SessionStore, did: &str, endpoint: &str, access_token: &str) -> String {
    let scope = format!("atproto rpc:{NSID}?aud=* space:{MEMBERS_SCENE}?authority={WORLD}&action=read");
    session_with_scope(store, did, endpoint, access_token, &scope).await
}

async fn session_with_scope(
    store: &SessionStore,
    did: &str,
    endpoint: &str,
    access_token: &str,
    scope: &str,
) -> String {
    let grant = Grant {
        did: did.into(),
        handle: "member.example.test".into(),
        pds: endpoint.into(),
        issuer: endpoint.into(),
        token_endpoint: format!("{endpoint}/oauth/token"),
        revocation_endpoint: None,
        access_token: access_token.into(),
        refresh_token: "unused".into(),
        expires_at: (Utc::now() + chrono::Duration::minutes(10)).timestamp(),
        scope: scope.into(),
        dpop_private_key: vec![1; 32],
    };
    store
        .create_session(&grant, Utc::now() + chrono::Duration::minutes(10))
        .await
        .expect("seal session")
}

struct TenorFixture {
    shard: Handle,
    resolver: Arc<dyn IdentityResolver>,
    origin: String,
    space: SpaceUri,
    unavailable: Arc<AtomicBool>,
    _server: Running,
}

async fn open_fixture_scene(shard: &Handle, op: &str, label: Option<String>) -> SpaceUri {
    // A trusted fixture caller opens the reserved Space through the real scene operation.
    let open = OpenMembersScene::with_directory_label(
        Caller::Service {
            did: BOB.into(),
            lxm: motet_lexicons::at_motet_pilot_play_openmembersscene::NSID.into(),
            audience: WORLD.into(),
            jti: Some(op.into()),
            expires_at: u64::try_from(Utc::now().timestamp() + 55).expect("Unix expiry"),
        },
        OpenInput {
            op: op.into(),
            world: WORLD.into(),
            title: "Private scene".into(),
            location: None,
            arc: None,
            cast: vec![BOB.into()],
        },
        label,
    )
    .expect("trusted scene request");
    let scene = shard
        .run(open)
        .await
        .expect("shard running")
        .expect("open members scene")
        .scene;
    known_space(WORLD, &format!("at:space/{WORLD}/{MEMBERS_SCENE}/{scene}")).expect("private scene")
}

async fn tenor(fetcher: &Fetcher, pds: &PlayerPds, pds_origin: &str, join_alice: bool) -> TenorFixture {
    let (tenor_origin, tenor_listener) = listen().await;
    let shard = spawn(
        Shard::open(
            Arc::new(InMemory::new()),
            "private-reader",
            Arc::new(MasterKey::from_bytes(&[13; 32])),
        )
        .await
        .expect("open fixture shard"),
        Options {
            max_batch: 8,
            checkpoint_every: Duration::from_secs(3600),
        },
    );
    let world_doc = shard
        .run(JoinWorld {
            endpoint: tenor_origin.clone(),
            join_alice,
        })
        .await
        .expect("shard running")
        .expect("join both members");
    let space = open_fixture_scene(&shard, "fixture-open-scene", None).await;
    let resolver: Arc<dyn IdentityResolver> = Arc::new(Directory(BTreeMap::from([
        (WORLD, world_doc),
        (
            ALICE,
            document(ALICE, pds.signers.get(ALICE).expect("Alice signer"), pds_origin, false),
        ),
        (
            BOB,
            document(BOB, pds.signers.get(BOB).expect("Bob signer"), pds_origin, false),
        ),
    ])));
    let hosting = Hosting::new(
        &Url::parse(&tenor_origin).expect("tenor URL"),
        vec![],
        "https://plc.example.test".into(),
        fetcher.clone(),
        vec![],
    )
    .expect("tenor configuration");
    let audience = hosting.audience().to_owned();
    let unavailable = Arc::new(AtomicBool::new(false));
    let offline = Arc::clone(&unavailable);
    let router = api::router(
        Arc::new(api::State {
            shard: shard.clone(),
            hosting: Arc::new(hosting),
            records: Pds::new(fetcher.clone(), Arc::clone(&resolver)),
        }),
        motet_xrpc::service_auth::authenticate(
            Arc::clone(&resolver),
            Arc::new(move |aud| api::accepts_audience(aud, &audience)),
        ),
    )
    .expect("real tenor routes")
    .layer(axum::middleware::from_fn(move |request: Request, next: Next| {
        let offline = Arc::clone(&offline);
        async move {
            if offline.load(Ordering::SeqCst) && request.uri().path().ends_with(NSID) {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            next.run(request).await
        }
    }));
    let server = serve(tenor_listener, router);
    TenorFixture {
        shard,
        resolver,
        origin: tenor_origin,
        space,
        unavailable,
        _server: server,
    }
}

async fn mint_member_sync(
    fixture: &TenorFixture,
    client: &Client<'_>,
    space: &SpaceUri,
    session: SessionRef,
    member: &str,
    signer: &KeyData,
) -> Result<MemberCredential, credentials::CredentialError> {
    // Use real member delegation and tenor minting; the separate app-assertion
    // acquisition path is not under test here and needs HTTPS client metadata.
    let binding = generate_key(KeyType::P256Private).expect("credential binding key");
    let prepared = prepare_mint(
        fixture.shard.reader(),
        fixture.resolver.as_ref(),
        client.fetcher(),
        MintRequest {
            space: space.clone(),
            delegation_token: Some(create_delegation_token(member, space, signer, 60).expect("member delegation")),
            client_attestation: None,
            credential_key: to_public(&binding).expect("public binding key").to_string(),
            notify: None,
        },
    )
    .await
    .expect("verify the member delegation");
    let minted = authorize_sync(&fixture.shard, client.fetcher(), prepared)
        .await
        .expect("shard running")?;
    Ok(MemberCredential {
        instance: Arc::clone(&client.instance),
        session,
        member: member.into(),
        space: space.clone(),
        authority: client.authority(WORLD).await.expect("verified host"),
        grant: SpaceCredentialGrant::from_parts(minted.credential, binding).expect("key-bound sync grant"),
        grant_generation: 0,
    })
}

async fn scene_audience(fixture: &TenorFixture) -> (SpaceGeneration, u64) {
    let space = &fixture.space;
    let scene_info = spaces::info(fixture.shard.reader(), space)
        .await
        .expect("created scene Space");
    let roster = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("World roster URI");
    let roster_info = spaces::info(fixture.shard.reader(), &roster)
        .await
        .expect("created roster Space");
    assert_eq!(&scene_info.space, space);
    assert_eq!(roster_info.space, roster);
    assert_ne!(scene_info.generation, roster_info.generation);
    let audience = SpaceGeneration {
        space: SpaceId {
            authority: WORLD.into(),
            kind: MEMBERS_SCENE.into(),
            key: space.space_key.as_str().into(),
        },
        generation: Tid::decode(&scene_info.generation)
            .expect("canonical scene TID")
            .as_u64(),
    };
    let roster_generation = Tid::decode(&roster_info.generation)
        .expect("canonical roster TID")
        .as_u64();
    (audience, roster_generation)
}

const STAMP: &str = "2026-12-08T00:00:00Z";
const FIRST_REV: &str = "3k5c5oqqa2222";

fn snapshot_record(collection: &str, key: &str, value: &serde_json::Value) -> SerializedRecord {
    SerializedRecord::encode(collection, key, value).expect("canonical record")
}

fn snapshot_scene(scene: &str) -> SerializedRecord {
    snapshot_record(
        Scene::NSID,
        scene,
        &json!({
            "$type": Scene::NSID, "title": "Private scene", "state": "open", "cast": [BOB],
            "openedBy": BOB, "createdAt": STAMP,
        }),
    )
}

pub(super) fn snapshot_post(scene: &str, key: &str, body: &str) -> SerializedRecord {
    snapshot_record(
        Post::NSID,
        key,
        &json!({
            "$type": Post::NSID, "world": WORLD, "scene": scene, "body": body,
            "register": "out-of-character", "createdAt": STAMP,
        }),
    )
}

fn pin(space: &SpaceUri, repo: &str, record: &SerializedRecord) -> serde_json::Value {
    let uri = RecordUri::new(
        space.clone(),
        repo.into(),
        record.collection.clone(),
        record.rkey.clone(),
    );
    json!({"uri": uri.to_string(), "cid": record.cid.to_string()})
}

fn snapshot_admission(space: &SpaceUri, key: &str, record: &SerializedRecord, seq: u64) -> SerializedRecord {
    snapshot_record(
        Admission::NSID,
        key,
        &json!({
            "$type": Admission::NSID, "post": pin(space, BOB, record), "author": BOB,
            "scene": space.space_key.as_str(), "place": {"epoch": 1, "seq": seq},
            "authorityRev": 1, "createdAt": STAMP,
        }),
    )
}

async fn ingest_snapshot(
    indexer: &mut Indexer,
    audience: &SpaceGeneration,
    repo: &str,
    rev: &str,
    mut records: Vec<SerializedRecord>,
) -> (u64, SnapshotHead) {
    records.sort_by_cached_key(SerializedRecord::path);
    let snapshot = verified_fixture(audience, repo, rev, records).await;
    let seq = indexer
        .ingest_private(PrivateIngestScope::new(&mut audience.clone(), repo), &snapshot)
        .await
        .expect("archive verified snapshot");
    (
        seq,
        SnapshotHead::verified(&snapshot).expect("authenticated snapshot head"),
    )
}

pub(super) fn fixture_audience() -> SpaceGeneration {
    SpaceGeneration {
        space: SpaceId {
            authority: WORLD.into(),
            kind: MEMBERS_SCENE.into(),
            key: "3k5c5oqqa2223".into(),
        },
        generation: 1,
    }
}

pub(super) async fn long_scene(pool: &PgPool, audience: &SpaceGeneration) -> Arc<PrivateStore> {
    let store = Arc::new(PrivateStore::new(
        Arc::new(InMemory::new()),
        [14; 32],
        Zeroizing::new([15; 32]),
    ));
    let archive = Archive::new(Arc::new(InMemory::new()), "long-scene").with_private_store(Arc::clone(&store));
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let space = known_space(WORLD, &audience.space.space_ref()).unwrap();
    let key = space.space_key.as_str();
    let mut world = vec![snapshot_scene(key)];
    let mut posts = Vec::new();
    for seq in 1..=16 {
        let rkey = Tid::from_parts(seq, 0).encode();
        let body = format!("{seq:02}{}", "\"".repeat(65_534));
        let post = snapshot_post(key, &rkey, &body);
        world.push(snapshot_admission(&space, &rkey, &post, seq));
        posts.push(post);
    }
    ingest_snapshot(&mut indexer, audience, WORLD, FIRST_REV, world).await;
    let snapshot = verified_fixture(audience, BOB, FIRST_REV, posts).await;
    indexer
        .ingest_private(PrivateIngestScope::new(&mut audience.clone(), BOB), &snapshot)
        .await
        .unwrap();
    let mut budget = AuthorRetentionBudget::default();
    for post in snapshot.records() {
        indexer
            .retain_private_author(
                PrivateIngestScope::new(&mut audience.clone(), BOB),
                &snapshot,
                &post.rkey,
                &post.cid.to_string(),
                &mut budget,
            )
            .await
            .unwrap();
    }
    store
}

/// Absence and a changed World head are not evidence of an empty scene. A
/// World admission also blocks an empty page before the author body arrives.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn only_current_verified_empty_world_is_serviceable() {
    use private_scene::{RefreshError, RefreshPlace, RefreshState, plan_refresh};

    let pool = motet_testkit::services::database().await;
    let bucket = motet_testkit::services::bucket();
    let store = Arc::new(PrivateStore::new(
        Arc::clone(&bucket),
        [14; 32],
        Zeroizing::new([15; 32]),
    ));
    let archive = Archive::new(bucket, "empty-world").with_private_store(store);
    let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("open archive");
    let audience = fixture_audience();
    let key = audience.space.key.as_str();
    let space = known_space(WORLD, &audience.space.space_ref()).expect("scene Space");
    let scene = snapshot_scene(key);
    let empty = verified_fixture(&audience, WORLD, FIRST_REV, vec![scene.clone()]).await;
    let first = SnapshotHead::verified(&empty).expect("verified empty head");
    assert!(matches!(
        plan_refresh(&pool, &audience, 0, &first, None).await,
        Err(RefreshError::Unavailable)
    ));
    let first_seq = indexer
        .ingest_private(PrivateIngestScope::new(&mut audience.clone(), WORLD), &empty)
        .await
        .expect("archive empty snapshot");
    let (_, page) = plan_refresh(&pool, &audience, first_seq, &first, None)
        .await
        .expect("current verified scene has an empty plan");
    assert_eq!(page.scene.pin.cid, scene.cid.to_string());
    assert_eq!(page.places.len(), 0);
    assert_eq!(page.next, None);

    let post = snapshot_post(key, "3k5c5oqqa2242", "This author repo has not arrived");
    let admission = snapshot_admission(&space, "3k5c5oqqa2243", &post, 1);
    let (advanced_seq, advanced) =
        ingest_snapshot(&mut indexer, &audience, WORLD, "3k5c5oqqa2232", vec![scene, admission]).await;
    assert!(matches!(
        plan_refresh(&pool, &audience, first_seq, &first, None).await,
        Err(RefreshError::Stale)
    ));
    let (_, page) = plan_refresh(&pool, &audience, advanced_seq, &advanced, None)
        .await
        .expect("the World is current, but the author needs to be fetched");
    assert!(
        matches!(page.places.as_slice(), [RefreshPlace {state: RefreshState::NeedsSnapshot(pin), ..}]
        if pin.author == BOB && pin.rkey == post.rkey && pin.cid == post.cid.to_string())
    );

    let (removed_seq, removed) = ingest_snapshot(&mut indexer, &audience, WORLD, "3k5c5oqqa2233", Vec::new()).await;
    assert!(matches!(
        plan_refresh(&pool, &audience, removed_seq, &removed, None).await,
        Err(RefreshError::Unavailable)
    ));
}

async fn retain_authored(
    indexer: &mut Indexer,
    audience: &SpaceGeneration,
    rev: &str,
    mut records: Vec<SerializedRecord>,
    pins: [(&str, String); 2],
) {
    records.sort_by_cached_key(SerializedRecord::path);
    let author = verified_fixture(audience, BOB, rev, records).await;
    let mut budget = AuthorRetentionBudget::default();
    for (rkey, cid) in pins {
        indexer
            .retain_private_author(
                PrivateIngestScope::new(&mut audience.clone(), BOB),
                &author,
                rkey,
                &cid,
                &mut budget,
            )
            .await
            .expect("retain only that admitted pin");
    }
}

async fn scene_archive(
    pool: &PgPool,
    audience: &SpaceGeneration,
    space: &SpaceUri,
) -> (Archive, Arc<PrivateStore>, String) {
    let store = Arc::new(PrivateStore::new(
        motet_testkit::services::bucket(),
        [14; 32],
        Zeroizing::new([15; 32]),
    ));
    let archive = Archive::new(motet_testkit::services::bucket(), "archive").with_private_store(Arc::clone(&store));
    let mut indexer = Indexer::start(pool.clone(), &archive)
        .await
        .expect("open private scene archive");
    let key = space.space_key.as_str();
    let early = snapshot_post(key, "3k5c5oqqa2223", "Early admitted passage");
    let late = snapshot_post(key, "3k5c5oqqa2224", "Late admitted passage");
    let removed = snapshot_post(key, "3k5c5oqqa2225", "Deleted and reappeared prose");
    let closed = snapshot_post(key, "3k5c5oqqa2226", "Closed prose");
    let changed = snapshot_post(key, "3k5c5oqqa2227", "Ambiguous restored prose");
    let pending = snapshot_post(key, "3k5c5oqqa2232", "Prose seen in another generation only");
    let draft = snapshot_post(key, "3k5c5oqqa2233", "Unadmitted prose");
    let retired = snapshot_post(key, "3k5c5oqqa2234", "Retired World admission");
    let closed_admission = snapshot_admission(space, "3k5c5oqqa2242", &closed, 6);
    let closing = snapshot_record(
        Closing::NSID,
        "3k5c5oqqa2243",
        &json!({
            "$type": Closing::NSID, "admission": pin(space, WORLD, &closed_admission), "post": pin(space, BOB, &closed),
            "scene": key, "place": {"epoch": 1, "seq": 6}, "createdAt": STAMP,
        }),
    );
    let other = SpaceGeneration {
        generation: audience.generation ^ 1,
        ..audience.clone()
    };
    ingest_snapshot(&mut indexer, &other, BOB, FIRST_REV, vec![pending.clone()]).await;
    let mut world = vec![
        snapshot_scene(key),
        snapshot_admission(space, "3k5c5oqqa2244", &early, 2),
        snapshot_admission(space, "3k5c5oqqa2245", &late, 10),
        snapshot_admission(space, "3k5c5oqqa2246", &removed, 4),
        closed_admission,
        closing,
        snapshot_admission(space, "3k5c5oqqa2247", &changed, 8),
        snapshot_admission(space, "3k5c5oqqa2253", &pending, 14),
        snapshot_admission(space, "3k5c5oqqa2254", &early, 14),
    ];
    let retired_admission = snapshot_admission(space, "3k5c5oqqa2255", &retired, 11);
    world.push(retired_admission.clone());
    ingest_snapshot(&mut indexer, audience, WORLD, FIRST_REV, world.clone()).await;
    let pins = [
        ("3k5c5oqqa2223", early.cid.to_string()),
        ("3k5c5oqqa2224", late.cid.to_string()),
    ];
    let mut posts = vec![early, late, closed, draft, retired];
    let stable = posts.len();
    posts.extend([removed.clone(), changed.clone()]);
    ingest_snapshot(&mut indexer, audience, BOB, FIRST_REV, posts.clone()).await;
    retain_authored(&mut indexer, audience, FIRST_REV, posts.clone(), pins).await;
    posts.truncate(stable);
    posts.push(snapshot_post(key, &changed.rkey, "Unadmitted author edit"));
    ingest_snapshot(&mut indexer, audience, BOB, "3k5c5oqqa2232", posts.clone()).await;
    posts.pop();
    posts.extend([removed, changed]);
    ingest_snapshot(&mut indexer, audience, BOB, "3k5c5oqqa2233", posts).await;

    // World snapshots remove and return the exact admission at place 11.
    // Its author never removes or edits the post.
    world.pop();
    ingest_snapshot(&mut indexer, audience, WORLD, "3k5c5oqqa2232", world.clone()).await;
    world.push(retired_admission);
    ingest_snapshot(&mut indexer, audience, WORLD, "3k5c5oqqa2233", world).await;

    let foreign_key = "3k5c5oqqa2262";
    let foreign_space = SpaceGeneration {
        space: SpaceId {
            key: foreign_key.into(),
            ..audience.space.clone()
        },
        generation: audience.generation,
    };
    ingest_snapshot(
        &mut indexer,
        &foreign_space,
        WORLD,
        FIRST_REV,
        vec![snapshot_scene(foreign_key)],
    )
    .await;
    (archive, store, foreign_space.space.space_ref())
}

async fn joined_page(
    pool: &PgPool,
    client: &Client<'_>,
    audience: &SpaceGeneration,
    space: &SpaceUri,
    bob: &SessionRef,
    sponsor: &MemberCredential,
) -> (Arc<PrivateStore>, Vec<u8>) {
    let (archive, store, foreign_space) = scene_archive(pool, audience, space).await;
    let scene = space.space_key.as_str();
    let bob_page = || client.stage_admitted_scene(bob, pool, &store, WORLD, scene, None);
    let original = bob_page()
        .await
        .expect("authorized page")
        .release(sponsor)
        .await
        .expect("current reader");
    let output: serde_json::Value = serde_json::from_slice(&original).expect("page JSON");
    assert_eq!(output.pointer("/scene/value/title"), Some(&json!("Private scene")));
    let places = output["places"].as_array().expect("place list");
    let prose: Vec<_> = places
        .iter()
        .map(|p| {
            (
                p["place"]["seq"].as_u64().unwrap(),
                p.pointer("/post/value/body").and_then(serde_json::Value::as_str),
            )
        })
        .collect();
    assert_eq!(
        prose,
        [
            (2, Some("Early admitted passage")),
            (4, None),
            (6, None),
            (10, Some("Late admitted passage"))
        ]
    );

    let first_post = snapshot_post(scene, "3k5c5oqqa2223", "Early admitted passage");
    let admitted = pin(space, BOB, &first_post);
    assert_eq!(places[0].pointer("/post/uri"), admitted.get("uri"));
    assert_eq!(places[0].pointer("/post/cid"), admitted.get("cid"));
    assert_eq!(places[1].get("post"), Some(&serde_json::Value::Null));
    assert_eq!(places[2].get("post"), Some(&serde_json::Value::Null));

    // Both scene bodies hash to the same CID. A locator copied from the other
    // Space must still fail closed, and replay must restore the correct pin.
    let transplant = sqlx::query(
        "UPDATE projection.private_versions AS target SET payload=source.payload
         FROM projection.private_versions AS source WHERE target.space=$1 AND source.space=$2
           AND target.collection=$3 AND source.collection=target.collection AND source.cid=target.cid",
    )
    .bind(audience.space.space_ref())
    .bind(foreign_space)
    .bind(Scene::NSID)
    .execute(pool)
    .await
    .expect("install foreign locator");
    assert_eq!(transplant.rows_affected(), 1);
    assert!(matches!(bob_page().await, Err(SceneError::Unavailable)));
    projection::rebuild(pool, &archive)
        .await
        .expect("rebuild offline from archive");
    let rebuilt = bob_page()
        .await
        .expect("rebuilt page")
        .release(sponsor)
        .await
        .expect("live reader after rebuild");
    assert_eq!(rebuilt, original);
    (store, original)
}

async fn check_reader_bindings(
    client: &Client<'_>,
    alice: &SessionRef,
    audience: &SpaceGeneration,
    roster_generation: u64,
    pds_state: &PlayerPds,
    sponsor: &MemberCredential,
) {
    let response = || PrivateResponse::new(audience.clone(), BODY.to_vec());
    let old = SpaceGeneration {
        generation: roster_generation,
        ..audience.clone()
    };
    let wrong_generation = client
        .check_reader(alice, PrivateResponse::new(old, BODY.to_vec()))
        .await
        .expect_err("the roster generation cannot identify the scene");
    assert!(
        matches!(wrong_generation, ReaderError::Audience),
        "{wrong_generation:?}"
    );
    let wrong = client
        .check_reader(alice, response())
        .await
        .expect("Alice can initially read");
    pds_state.wrong_issuer.store(true, Ordering::SeqCst);
    let wrong_issuer = wrong.release(sponsor).await.expect_err("Bob cannot impersonate Alice");
    assert!(matches!(wrong_issuer, ReaderError::Unavailable), "{wrong_issuer:?}");
    pds_state.wrong_issuer.store(false, Ordering::SeqCst);

    assert_eq!(
        client
            .check_reader(alice, response())
            .await
            .unwrap()
            .release(sponsor)
            .await
            .unwrap(),
        BODY
    );
}

async fn denies_before_projection(
    client: &Client<'_>,
    alice: &SessionRef,
    pool: &PgPool,
    private: &PrivateStore,
    key: &str,
) {
    let closed_pool = PgPoolOptions::new().connect_lazy_with(pool.connect_options().as_ref().clone());
    closed_pool.close().await;
    for key in [key, "3k5c5oqqa2272"] {
        // A terminated pool would fail the page lookup. Neither request may reach it.
        assert!(matches!(
            client
                .stage_admitted_scene(alice, &closed_pool, private, WORLD, key, None)
                .await,
            Err(SceneError::Reader(ReaderError::NotFound))
        ));
    }
}

/// Losing membership blocks an already-staged reply even when the other
/// reader's signed sync grant is still accepted. Also catches an old incarnation,
/// accepting a token for the other session's subject, and stale fallback on outage.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn revoked_reader_cannot_release_staged_bytes_while_bob_still_syncs() {
    let (pds_origin, pds_listener) = listen().await;
    let pds_state = Arc::new(PlayerPds {
        signers: [ALICE, BOB]
            .into_iter()
            .map(|did| (did, generate_key(KeyType::K256Private).expect("member key")))
            .collect(),
        wrong_issuer: AtomicBool::new(false),
    });
    let _pds_server = serve(
        pds_listener,
        Router::new()
            .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
            .with_state(Arc::clone(&pds_state)),
    );
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback test policy");
    let fixture = tenor(&fetcher, &pds_state, &pds_origin, true).await;
    let space = &fixture.space;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("AppView migrations");
    let store = SessionStore::new(pool.clone(), [12; 32]);
    let alice = session(&store, ALICE, &pds_origin, "alice-fixture").await;
    let bob = session(&store, BOB, &pds_origin, "bob-fixture").await;
    let expired_cookie = session_cookie(&store, ALICE, &pds_origin, "unused-fixture").await;
    let logged_out = SessionRef::from_cookie(&expired_cookie).expect("session reference");
    store.revoke(&expired_cookie).await.expect("log out the other session");
    let pds = PdsClient::new(
        fetcher.clone(),
        store,
        OAuthClient {
            client_id: "https://app.example.test/oauth/client-metadata.json".into(),
            redirect_uri: "https://app.example.test/oauth/callback".into(),
            private_signing_key_data: generate_key(KeyType::P256Private).expect("fixture OAuth signing key"),
        },
    );
    let client = Client::new(&pds, fixture.resolver.as_ref(), &fixture.origin).expect("known private Space host");
    let sponsor = mint_member_sync(
        &fixture,
        &client,
        space,
        bob,
        BOB,
        pds_state.signers.get(BOB).expect("Bob signer"),
    )
    .await
    .expect("grant Bob sync access");
    let (audience, roster_generation) = scene_audience(&fixture).await;
    let (private, original_page) = joined_page(&pool, &client, &audience, space, &bob, &sponsor).await;
    let key = space.space_key.as_str();
    assert!(matches!(
        client
            .stage_admitted_scene(&logged_out, &pool, &private, WORLD, key, None)
            .await,
        Err(SceneError::Reader(ReaderError::Session))
    ));
    let alice_page = client
        .stage_admitted_scene(&alice, &pool, &private, WORLD, key, None)
        .await
        .expect("Alice stages a page before removal");
    check_reader_bindings(&client, &alice, &audience, roster_generation, &pds_state, &sponsor).await;
    let response = || PrivateResponse::new(audience.clone(), BODY.to_vec());
    let pending = client
        .check_reader(&alice, response())
        .await
        .expect("Alice can still read");
    let bob_pending = client.check_reader(&bob, response()).await.expect("Bob can read");
    fixture
        .shard
        .run(RemoveAlice)
        .await
        .expect("shard running")
        .expect("remove Alice");
    let removed = pending
        .release(&sponsor)
        .await
        .expect_err("removed Alice cannot receive the staged bytes");
    assert!(matches!(removed, ReaderError::NotFound), "{removed:?}");
    assert_eq!(bob_pending.release(&sponsor).await.unwrap(), BODY);
    assert!(matches!(
        alice_page.release(&sponsor).await,
        Err(SceneError::Reader(ReaderError::NotFound))
    ));
    denies_before_projection(&client, &alice, &pool, &private, key).await;
    let bob_page = client
        .stage_admitted_scene(&bob, &pool, &private, WORLD, key, None)
        .await
        .expect("Bob still reads");
    assert_eq!(
        bob_page.release(&sponsor).await.expect("Bob still sponsors"),
        original_page
    );

    let pending = client.check_reader(&bob, response()).await.expect("Bob still reads");
    fixture.unavailable.store(true, Ordering::SeqCst);
    let offline = pending
        .release(&sponsor)
        .await
        .expect_err("the final outage cannot use the old verdict");
    assert!(matches!(offline, ReaderError::Unavailable), "{offline:?}");
}

struct RosterFixture {
    fixture: TenorFixture,
    pds_state: PlayerPds,
    pds: PdsClient,
    space: SpaceUri,
    store: SessionStore,
    alice: SessionRef,
    bob: SessionRef,
}

async fn roster_fixture(join_alice: bool) -> RosterFixture {
    let (pds_origin, _listener) = listen().await;
    let pds_state = PlayerPds {
        signers: [ALICE, BOB]
            .into_iter()
            .map(|did| (did, generate_key(KeyType::K256Private).expect("member key")))
            .collect(),
        wrong_issuer: AtomicBool::new(false),
    };
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback test policy");
    let fixture = tenor(&fetcher, &pds_state, &pds_origin, join_alice).await;
    let space = known_space(WORLD, &format!("at:space/{WORLD}/{MEMBERS}/self")).expect("canonical roster");
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("AppView migrations");
    let store = SessionStore::new(pool, [12; 32]);
    let scope = format!("atproto space:{MEMBERS}?authority={WORLD}&skey=self&action=read");
    let cookie = session_with_scope(&store, ALICE, &pds_origin, "alice-fixture", &scope).await;
    let alice = SessionRef::from_cookie(&cookie).expect("same reader session");
    let bob = session_with_scope(&store, BOB, &pds_origin, "bob-fixture", &scope).await;
    let bob = SessionRef::from_cookie(&bob).expect("second reader session");
    let pds = PdsClient::new(
        fetcher,
        store.clone(),
        OAuthClient {
            client_id: "https://app.example.test/oauth/client-metadata.json".into(),
            redirect_uri: "https://app.example.test/oauth/callback".into(),
            private_signing_key_data: generate_key(KeyType::P256Private).expect("fixture OAuth signing key"),
        },
    );
    RosterFixture {
        fixture,
        pds_state,
        pds,
        space,
        store,
        alice,
        bob,
    }
}

/// The directory does not require the creator receipt or a known scene key.
/// Real tenor grants, signed repo heads and pins decide what a later join sees.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL"]
async fn roster_discovers_a_scene_after_join_and_refuses_a_removed_member() {
    let RosterFixture {
        fixture,
        pds_state,
        pds,
        space,
        alice,
        bob,
        ..
    } = roster_fixture(false).await;
    let client = Client::new(&pds, fixture.resolver.as_ref(), &fixture.origin).expect("known private Space host");
    let signer = pds_state.signers.get(ALICE).expect("Alice signer");
    assert!(matches!(
        mint_member_sync(&fixture, &client, &space, alice, ALICE, signer).await,
        Err(credentials::CredentialError::AccountNotAuthorized)
    ));
    fixture
        .shard
        .run(JoinAlice)
        .await
        .expect("shard running")
        .expect("member joins after scene open");
    let reader = mint_member_sync(&fixture, &client, &space, alice, ALICE, signer)
        .await
        .expect("member credential");
    let before = client
        .read_current_roster(&alice, &reader)
        .await
        .expect("read joined roster without knowing any scene key");
    assert_eq!(
        json!(before),
        json!({"sceneKeys": [fixture.space.space_key.as_str()], "complete": true})
    );
    assert!(
        matches!(
            client.read_current_roster(&bob, &reader).await,
            Err(RosterError::Refused)
        ),
        "one member cannot borrow the other's credential"
    );
    fixture
        .shard
        .run(RemoveAlice)
        .await
        .expect("shard running")
        .expect("remove member");
    assert!(client.read_current_roster(&alice, &reader).await.is_err());
    let survivor = mint_member_sync(
        &fixture,
        &client,
        &space,
        bob,
        BOB,
        pds_state.signers.get(BOB).expect("Bob signer"),
    )
    .await
    .expect("survivor's own credential");
    assert_eq!(
        client
            .read_current_roster(&bob, &survivor)
            .await
            .expect("survivor still reads"),
        before
    );

    check_labeled_roster(&fixture, &client, &bob, &survivor).await;
    check_empty_and_ambiguous_roster(&fixture, &client, &bob, &survivor).await;
}

/// Listing by unique label or stopping at the first page strands players. Each visible
/// choice must select exactly the displayed scene, even after the reserved index rows.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL"]
async fn member_directory_reopens_unlabeled_and_duplicate_scenes_only_from_a_current_page() {
    let setup = roster_fixture(true).await;
    let fixture = &setup.fixture;
    let alice = setup.alice;
    let client = Client::new(&setup.pds, fixture.resolver.as_ref(), &fixture.origin).expect("known private Space host");
    let reader = mint_member_sync(
        fixture,
        &client,
        &setup.space,
        alice,
        ALICE,
        &setup.pds_state.signers[ALICE],
    )
    .await
    .unwrap();
    let directory = SceneDirectory {
        session: &alice,
        world: WORLD,
        actor: ALICE,
        store: &setup.store,
    };
    let list = async |cursor: Option<&str>| {
        let ResultPage::Listed(page) = directory.with_credential(&client, &reader, cursor, None).await.unwrap() else {
            panic!("even a sole scene requires a choice");
        };
        page
    };
    let sole = list(None).await;
    assert_eq!(sole.choices.len(), 1);
    let mut scenes = vec![fixture.space.clone()];
    for i in 1..=16 {
        scenes.push(
            open_fixture_scene(
                &fixture.shard,
                &format!("fixture-directory-{i}"),
                Some("The quay".into()),
            )
            .await,
        );
    }
    let legacy = client.read_current_roster(&alice, &reader).await.unwrap();
    assert!(matches!(legacy.select(&alice, WORLD, None), Ok(SoleScene::Incomplete)));
    let first = list(None).await;
    let cursor = first.cursor.as_deref().expect("more scenes");
    let second = list(Some(cursor)).await;
    assert!(second.cursor.is_none());
    assert_eq!(first.choices.len() + second.choices.len(), scenes.len());
    let unnamed = &first.choices[0];
    assert_eq!(unnamed.label, None);
    assert_eq!(unnamed.code, sole.choices[0].code);
    let earlier = &first.choices[1];
    let later = second.choices.last().unwrap();
    assert_eq!(earlier.label.as_deref(), Some("The quay"));
    assert_eq!(earlier.label, later.label);
    assert_ne!(earlier.code, later.code);
    let printed = json!([first, second]).to_string();
    assert!(!printed.contains("Private scene"));
    assert!(!scenes.iter().any(|scene| printed.contains(scene.space_key.as_str())));
    for (after, entry, space) in [
        (None, unnamed, &fixture.space),
        (Some(cursor), later, scenes.last().unwrap()),
    ] {
        let ResultPage::Selected(selection) = directory
            .with_credential(&client, &reader, after, Some(&entry.choice))
            .await
            .unwrap()
        else {
            panic!("the displayed entry must select its target");
        };
        assert_eq!(selection.consent_target(), Some((alice, space, None)));
    }
    for (after, token) in [
        (None, &sole.choices[0].choice),
        (Some(cursor), &earlier.choice),
        (None, &later.choice),
    ] {
        assert!(matches!(
            directory.with_credential(&client, &reader, after, Some(token)).await,
            Err(RosterError::Refused)
        ));
    }
    check_directory_bindings(&setup, &client, &reader, &directory, &first, scenes.last().unwrap()).await;
}

// A valid credential for a different session, a stale page, or a revoked
// membership must never keep a choice usable.
async fn check_directory_bindings(
    setup: &RosterFixture,
    client: &Client<'_>,
    reader: &MemberCredential,
    directory: &SceneDirectory<'_>,
    first: &DirectoryPage,
    last: &SpaceUri,
) {
    let cursor = first.cursor.as_deref().unwrap();
    let unnamed = &first.choices[0];
    let owner = mint_member_sync(
        &setup.fixture,
        client,
        &setup.space,
        setup.bob,
        BOB,
        &setup.pds_state.signers[BOB],
    )
    .await
    .unwrap();
    let other = SceneDirectory {
        session: &setup.bob,
        actor: BOB,
        ..*directory
    };
    assert!(other.with_credential(client, &owner, Some(cursor), None).await.is_err());
    assert!(
        other
            .with_credential(client, &owner, None, Some(&unnamed.choice))
            .await
            .is_err()
    );
    remove_hint(&setup.fixture, last).await;
    assert!(
        directory
            .with_credential(client, reader, Some(cursor), None)
            .await
            .is_err()
    );
    let ResultPage::Listed(current) = directory.with_credential(client, reader, None, None).await.unwrap() else {
        panic!("a fresh first page must still list surviving entries");
    };
    assert_eq!(current.choices[0].code, first.choices[0].code);
    assert!(matches!(
        directory
            .with_credential(client, reader, None, Some(&unnamed.choice))
            .await,
        Err(RosterError::Refused)
    ));
    setup.fixture.shard.run(RemoveAlice).await.unwrap().unwrap();
    assert!(directory.with_credential(client, reader, None, None).await.is_err());
    assert!(
        directory
            .with_credential(client, reader, None, Some(&current.choices[0].choice))
            .await
            .is_err()
    );
}

// Both scenes have the same title. Only the explicit label belongs in the picker.
async fn check_labeled_roster(
    fixture: &TenorFixture,
    client: &Client<'_>,
    session: &SessionRef,
    reader: &MemberCredential,
) {
    let second = open_fixture_scene(&fixture.shard, "fixture-labeled", Some("The quay".into())).await;
    let directory = client
        .read_current_roster(session, reader)
        .await
        .expect("signed labels");
    assert!(!json!(directory).to_string().contains("The quay"));
    let SoleScene::Multiple(choices) = directory.select(session, WORLD, None).expect("member directory") else {
        panic!("expected a choice, not an automatic selection");
    };
    let [entry] = choices.as_slice() else {
        panic!("only the labeled scene should be offered")
    };
    assert_eq!(entry.choice.len(), 64);
    assert!(
        entry
            .choice
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    assert_eq!(json!(entry), json!({"label":"The quay", "choice":entry.choice}));
    let current = client.read_current_roster(session, reader).await.expect("fresh roster");
    let choice = Some(entry.choice.as_str());
    let SoleScene::Selected(selected) = current.select(session, WORLD, choice).expect("unchanged label") else {
        panic!("the displayed choice should select its exact target");
    };
    assert!(matches!(selected.consent_target(), Some((bound, space, None)) if bound == *session && space == &second));
    remove_hint(fixture, &second).await;
    let changed = client
        .read_current_roster(session, reader)
        .await
        .expect("recheck hints");
    assert!(matches!(
        changed.select(session, WORLD, choice),
        Err(RosterError::Refused)
    ));
    assert!(matches!(
        changed.select(session, WORLD, None),
        Ok(SoleScene::Selected(_))
    ));
}

async fn remove_hint(fixture: &TenorFixture, space: &SpaceUri) {
    let scene = spaces::info(fixture.shard.reader(), space)
        .await
        .expect("opened scene generation");
    fixture
        .shard
        .run(ChangeRosterFixture(SpaceWrite {
            action: OpAction::Delete,
            collection: motet_lexicons::group_opensocial_space::Space::NSID.into(),
            rkey: scene.generation,
            value: None,
            swap: None,
        }))
        .await
        .expect("shard running")
        .expect("retire the scene hint");
}

async fn check_empty_and_ambiguous_roster(
    fixture: &TenorFixture,
    client: &Client<'_>,
    bob: &SessionRef,
    survivor: &MemberCredential,
) {
    remove_hint(fixture, &fixture.space).await;
    let empty = client
        .read_current_roster(bob, survivor)
        .await
        .expect("a genuine eligible empty directory");
    assert!(empty.complete && empty.scene_keys.is_empty());

    // The host refuses public rosters. A signed legacy policy without an
    // explicit privacy flag must still fail closed, even for a current reader.
    let roster = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("roster");
    let row = spaces::record(fixture.shard.reader(), &roster, AccessRecord::NSID, "self")
        .await
        .expect("read roster policy")
        .expect("fixture has a policy");
    let mut policy: AccessRecord = atproto_dasl::from_slice(&row.value).expect("fixture access");
    policy.public = None;
    let mut access = SpaceWrite::create(AccessRecord::NSID, "self", &policy).expect("ambiguous roster policy");
    access.action = OpAction::Update;
    fixture
        .shard
        .run(ChangeRosterFixture(access))
        .await
        .expect("shard running")
        .expect("leave roster privacy unspecified");
    assert!(matches!(
        client.read_current_roster(bob, survivor).await,
        Err(RosterError::Refused)
    ));
}

struct ChangeRosterFixture(SpaceWrite);

impl Op for ChangeRosterFixture {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let roster = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS)?;
        spaces::write_as_world(txn, &roster, vec![self.0]).await?;
        Ok(())
    }
}
