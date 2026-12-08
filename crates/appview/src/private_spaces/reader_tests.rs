//! Join two sealed AppView sessions to the real tenor's authorization boundary.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use atproto_oauth::workflow::OAuthClient;
use atproto_record::datetime::Datetime;
use atproto_space::credential::create_delegation_token;
use atproto_space::space_repo::OpAction;
use axum::extract::{Query, Request, State};
use axum::middleware::Next;
use axum::response::IntoResponse as _;
use axum::{Json, Router, routing::get};
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_tenor_checkreaderaccess::NSID;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_net::Policy;
use motet_rules::Did;
use motet_spaces::SpaceId;
use motet_tenor::api;
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::pds::Pds;
use motet_tenor::scenes::{OpenInput, OpenMembersScene};
use motet_tenor::shard::{Handle, Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::credentials::{MintRequest, authorize_sync, prepare_mint};
use motet_tenor::spaces::{self, ProfileInput, SpaceError, SpaceWrite};
use motet_tenor::world::{Status, WorldInfo, bootstrap_members_only};
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;
use crate::MIGRATOR;
use crate::auth::pds::Grant;
use crate::auth::store::SessionStore;
use crate::private_spaces::access::{PrivateResponse, SpaceGeneration};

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
}

impl Op for JoinWorld {
    type Output = Document;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let world = Did::new(WORLD);
        let bob = Did::new(BOB);
        let signing = txn.generate_key(&world, Purpose::Signing).expect("World signer");
        txn.generate_key(&world, Purpose::Kem).expect("World KEM");
        let document = document(WORLD, &signing, &self.endpoint, true);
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
        Ok(document)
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
        scope: format!("atproto rpc:{NSID}?aud=* space:{MEMBERS_SCENE}?authority={WORLD}&action=read"),
        dpop_private_key: vec![1; 32],
    };
    let cookie = store
        .create_session(&grant, Utc::now() + chrono::Duration::minutes(10))
        .await
        .expect("seal session");
    SessionRef::from_cookie(&cookie).expect("sealed fixture session")
}

struct TenorFixture {
    shard: Handle,
    resolver: Arc<dyn IdentityResolver>,
    origin: String,
    space: SpaceUri,
    unavailable: Arc<AtomicBool>,
    _server: Running,
}

async fn open_fixture_scene(shard: &Handle) -> SpaceUri {
    // A trusted fixture caller opens the reserved Space through the real scene operation.
    let op = "fixture-open-scene";
    let open = OpenMembersScene::new(
        Caller::Service {
            did: BOB.into(),
            lxm: "at.motet.pilot.play.openScene".into(),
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

async fn tenor(fetcher: &Fetcher, pds: &PlayerPds, pds_origin: &str) -> TenorFixture {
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
        })
        .await
        .expect("shard running")
        .expect("join both members");
    let space = open_fixture_scene(&shard).await;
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

async fn mint_bob_sync(
    fixture: &TenorFixture,
    client: &Client<'_>,
    space: &SpaceUri,
    bob: SessionRef,
    bob_signer: &KeyData,
) -> MemberCredential {
    // Use real member delegation and tenor minting; the separate app-assertion
    // acquisition path is not under test here and needs HTTPS client metadata.
    let binding = generate_key(KeyType::P256Private).expect("credential binding key");
    let prepared = prepare_mint(
        fixture.shard.reader(),
        fixture.resolver.as_ref(),
        client.fetcher(),
        MintRequest {
            space: space.clone(),
            delegation_token: Some(create_delegation_token(BOB, space, bob_signer, 60).expect("Bob delegation")),
            client_attestation: None,
            credential_key: to_public(&binding).expect("public binding key").to_string(),
            notify: None,
        },
    )
    .await
    .expect("verify Bob's delegation");
    let minted = authorize_sync(&fixture.shard, client.fetcher(), prepared)
        .await
        .expect("shard running")
        .expect("grant Bob sync access");
    MemberCredential {
        instance: Arc::clone(&client.instance),
        session: bob,
        member: BOB.into(),
        space: space.clone(),
        authority: client.authority(WORLD).await.expect("verified host"),
        grant: SpaceCredentialGrant::from_parts(minted.credential, binding).expect("key-bound sync grant"),
    }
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

/// Losing membership blocks an already-staged reply even when the other
/// reader's signed sync grant is still accepted. Also catches an old incarnation,
/// accepting a token for the other session's subject, and stale fallback on outage.
#[tokio::test]
#[ignore = "requires PostgreSQL (MOTET_TEST_DATABASE_URL)"]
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
    let fixture = tenor(&fetcher, &pds_state, &pds_origin).await;
    let space = &fixture.space;
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("AppView migrations");
    let store = SessionStore::new(pool, [12; 32]);
    let alice = session(&store, ALICE, &pds_origin, "alice-fixture").await;
    let bob = session(&store, BOB, &pds_origin, "bob-fixture").await;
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
    let sponsor = mint_bob_sync(
        &fixture,
        &client,
        space,
        bob,
        pds_state.signers.get(BOB).expect("Bob signer"),
    )
    .await;
    let (audience, roster_generation) = scene_audience(&fixture).await;
    let response = || PrivateResponse::new(audience.clone(), BODY.to_vec());
    let old = SpaceGeneration {
        generation: roster_generation,
        ..audience.clone()
    };
    let wrong_generation = client
        .check_reader(&alice, PrivateResponse::new(old, BODY.to_vec()))
        .await
        .expect_err("the roster generation cannot identify the scene");
    assert!(
        matches!(wrong_generation, ReaderError::Audience),
        "{wrong_generation:?}"
    );
    let wrong = client
        .check_reader(&alice, response())
        .await
        .expect("Alice can initially read");
    pds_state.wrong_issuer.store(true, Ordering::SeqCst);
    let wrong_issuer = wrong.release(&sponsor).await.expect_err("Bob cannot impersonate Alice");
    assert!(matches!(wrong_issuer, ReaderError::Unavailable), "{wrong_issuer:?}");
    pds_state.wrong_issuer.store(false, Ordering::SeqCst);

    let pending = client
        .check_reader(&alice, response())
        .await
        .expect("Alice can still read");
    let bob_pending = client.check_reader(&bob, response()).await.expect("Bob can read");
    assert_eq!(
        client
            .check_reader(&alice, response())
            .await
            .unwrap()
            .release(&sponsor)
            .await
            .unwrap(),
        BODY
    );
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

    let pending = client.check_reader(&bob, response()).await.expect("Bob still reads");
    fixture.unavailable.store(true, Ordering::SeqCst);
    let offline = pending
        .release(&sponsor)
        .await
        .expect_err("the final outage cannot use the old verdict");
    assert!(matches!(offline, ReaderError::Unavailable), "{offline:?}");
}
