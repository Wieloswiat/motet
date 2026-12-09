use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use atproto_record::datetime::Datetime;
use atproto_space::SpaceUri;
use atproto_space::space_repo::OpAction;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use bytes::Bytes;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_tenor_checkreaderaccess::NSID;
use motet_lexicons::group_opensocial_defs::SpaceGrant;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_net::identity::DidResolver;
use motet_net::{Fetcher, Policy};
use motet_rules::Did;
use motet_tenor::api;
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::pds::Pds;
use motet_tenor::shard::{Handle, Op, Options, Shard, Txn, spawn};
use motet_tenor::spaces::{self, AccessRecord, ProfileInput, SpaceError, SpaceWrite};
use motet_tenor::store::keys;
use motet_tenor::world::{Status, WorldInfo};
use motet_xrpc::service_auth::authenticate;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use tower::ServiceExt as _;

#[path = "fixtures/scene_reader_access.rs"]
mod scene_reader_access;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_WORLD: &str = "did:plc:dddddddddddddddddddddddd";
const ALICE: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const BOB: &str = "did:plc:cccccccccccccccccccccccc";
const OUTSIDE: &str = "did:plc:eeeeeeeeeeeeeeeeeeeeeeee";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("test clock follows the Unix epoch")
        .as_secs()
}

fn room(key: &str) -> SpaceUri {
    format!("at:space/{WORLD}/{}/{key}", spaces::GMS)
        .parse()
        .expect("fixture has a valid Space URI")
}

fn document(did: &str, key: &KeyData) -> Document {
    let key = to_public(key).expect("fixture key has a public part").to_string();
    serde_json::from_value(json!({
        "id": did,
        "verificationMethod": [{
            "id": format!("{did}#atproto"), "type": "Multikey", "controller": did,
            "publicKeyMultibase": key.strip_prefix("did:key:").expect("fixture uses did:key encoding"),
        }],
    }))
    .expect("fixture DID document is valid")
}

struct Directory(BTreeMap<&'static str, Document>);

#[async_trait::async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        self.0
            .get(did)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown test identity"))
    }
}

struct Bootstrap {
    members_only: bool,
}

impl Op for Bootstrap {
    type Error = SpaceError;
    type Output = (Document, Document);

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let world = Did::new(WORLD);
        let owner = Did::new(BOB);
        if !self.members_only {
            txn.begin_world(world.clone(), 1).expect("fixture World is new");
        }
        let signing = txn
            .generate_key(&world, Purpose::Signing)
            .expect("fixture generates a World signing key");
        txn.generate_key(&world, Purpose::Kem)
            .expect("fixture generates a World KEM key");
        let world_doc = document(WORLD, &signing);
        let other_doc = document(
            OTHER_WORLD,
            &txn.generate_key(&Did::new(OTHER_WORLD), Purpose::Signing)
                .expect("fixture generates a second World signing key"),
        );
        let info = WorldInfo {
            did: world.clone(),
            handle: "example.test".into(),
            owner: owner.clone(),
            epoch: 1,
            status: Status::Active,
            created: Datetime::now().into_string(),
            document: world_doc.clone(),
        };
        let role = if self.members_only {
            motet_tenor::world::bootstrap_members_only(txn, &info, ProfileInput::default()).await?;
            spaces::WORLD_MEMBER_ROLE
        } else {
            txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
            motet_tenor::repo::genesis(txn, &world).await?;
            spaces::bootstrap(txn, &world, &owner, ProfileInput::default()).await?;
            spaces::GM_ROLE
        };
        let members = spaces::world_space(&world, spaces::MEMBERS)?;
        let writes = [ALICE, OTHER_WORLD]
            .into_iter()
            .map(|member| {
                SpaceWrite::create(
                    Membership::NSID,
                    member,
                    &Membership {
                        member: member.into(),
                        roles: vec![role.into()],
                        created_at: Datetime::now().into_string(),
                        extra: serde_json::Map::new(),
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        spaces::write_as_world(txn, &members, writes).await?;
        if self.members_only {
            return Ok((world_doc, other_doc));
        }
        for (key, public) in [
            ("private", false),
            ("public", true),
            ("restricted", false),
            ("deleted", false),
        ] {
            spaces::create(
                txn,
                &room(key),
                AccessRecord {
                    public: Some(public),
                    grants: [spaces::OWNER_ROLE, spaces::GM_ROLE]
                        .into_iter()
                        .map(|role| SpaceGrant {
                            role: role.into(),
                            scopes: vec!["space:*?collection=*".into()],
                            extra: serde_json::Map::new(),
                        })
                        .collect(),
                    extra: serde_json::Map::new(),
                },
                false,
            )
            .await?;
        }
        let mut restricted = spaces::info_txn(txn, &room("restricted")).await?;
        restricted.allowed_clients = Some(vec!["https://client.example.test/metadata.json".into()]);
        txn.put(
            keys::space_info(&restricted.space),
            serde_json::to_vec(&restricted)?.into(),
        );
        spaces::delete(txn, &room("deleted")).await?;
        Ok((world_doc, other_doc))
    }
}

struct RemoveAlice;

impl Op for RemoveAlice {
    type Error = SpaceError;
    type Output = ();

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

struct PutRow(Vec<u8>, Bytes);

impl Op for PutRow {
    type Error = SpaceError;
    type Output = ();

    fn run(self, txn: &mut Txn<'_>) -> impl Future<Output = Result<(), SpaceError>> + Send {
        txn.put(self.0, self.1);
        ready(Ok(()))
    }
}

struct Fixture {
    shard: Handle,
    router: axum::Router,
    keys: BTreeMap<&'static str, KeyData>,
}

impl Fixture {
    async fn new() -> Self {
        Self::configured(false, false).await
    }

    async fn configured(members_only: bool, scene_reader: bool) -> Self {
        let shard = spawn(
            Shard::open(
                Arc::new(InMemory::new()),
                "reader-access",
                Arc::new(MasterKey::from_bytes(&[13; 32])),
            )
            .await
            .expect("in-memory shard opens"),
            Options {
                max_batch: 8,
                checkpoint_every: Duration::from_secs(3600),
            },
        );
        let (world, other) = shard
            .run(Bootstrap { members_only })
            .await
            .expect("shard is running")
            .expect("fixture World boots");
        let mut keys: BTreeMap<_, _> = [ALICE, BOB, OUTSIDE]
            .into_iter()
            .map(|did| {
                (
                    did,
                    generate_key(KeyType::K256Private).expect("fixture key generation succeeds"),
                )
            })
            .collect();
        let mut docs: BTreeMap<_, _> = keys.iter().map(|(&did, key)| (did, document(did, key))).collect();
        for (did, doc) in [(WORLD, world), (OTHER_WORLD, other)] {
            keys.insert(
                did,
                shard
                    .reader()
                    .key(&Did::new(did), Purpose::Signing)
                    .await
                    .expect("World key is readable")
                    .expect("fixture installed the World key"),
            );
            docs.insert(did, doc);
        }
        let fetcher = Fetcher::new(Policy::default()).expect("default HTTP policy builds");
        let plc = "https://plc.example.test";
        let hosting = Hosting::new(
            &"https://tenor.example.test"
                .parse()
                .expect("fixture uses a valid origin"),
            Vec::new(),
            plc.into(),
            fetcher.clone(),
            Vec::new(),
        )
        .expect("fixture tenor configuration is valid")
        .with_members_world_writes(members_only);
        let audience = hosting.audience().to_owned();
        let state = Arc::new(api::State {
            shard: shard.clone(),
            hosting: Arc::new(hosting),
            records: Pds::new(fetcher.clone(), Arc::new(DidResolver::new(fetcher, plc))),
        });
        let auth = authenticate(
            Arc::new(Directory(docs)),
            Arc::new(move |aud| api::accepts_audience(aud, &audience)),
        );
        let router = if scene_reader {
            api::router_with_members_scene_reader(state, auth)
        } else {
            api::router(state, auth)
        }
        .expect("tenor serves its registered methods");
        Self { shard, router, keys }
    }

    fn token(&self, issuer: &'static str, audience: &str, lxm: &str, jti: Option<&str>, expires: u64) -> String {
        let mut claims = Claims::new(JoseClaims {
            issuer: Some(issuer.into()),
            audience: Some(audience.into()),
            issued_at: Some(expires - motet_xrpc::service_auth::MAX_LIFETIME_SECS),
            expiration: Some(expires),
            json_web_token_id: jti.map(str::to_owned),
            ..JoseClaims::default()
        });
        claims.private.insert("lxm".into(), lxm.into());
        let key = self.keys.get(issuer).expect("fixture has an issuer key");
        let header = Header::try_from(key.clone()).expect("fixture uses a JWT signing algorithm");
        mint(key, &header, &claims).expect("fixture signs service auth claims")
    }

    async fn get(&self, space: &SpaceUri, token: Option<&str>, extra: Option<(&str, &str)>) -> (StatusCode, Value) {
        let mut endpoint =
            url::Url::parse(&format!("https://tenor.example.test/xrpc/{NSID}")).expect("fixture query URL is valid");
        endpoint.query_pairs_mut().append_pair("space", &space.to_string());
        if let Some((name, value)) = extra {
            endpoint.query_pairs_mut().append_pair(name, value);
        }
        let mut request = Request::builder().uri(&endpoint[url::Position::BeforePath..]);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::empty()).expect("fixture request is valid"))
            .await
            .unwrap();
        let status = response.status();
        if status != StatusCode::UNAUTHORIZED {
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .expect("authorized responses set cache control"),
                "private, no-store"
            );
        }
        let bytes = to_bytes(response.into_body(), 4096)
            .await
            .expect("bounded JSON body is readable");
        (status, serde_json::from_slice(&bytes).expect("query returns JSON"))
    }
}

/// The same still-valid token cannot preserve Alice's grant after removal, and Bob still reads.
/// Catches cached verdicts, a public fallback, mint/ledger writes and mutation-only JTI requirements.
#[tokio::test]
async fn fresh_checks_follow_member_revocation_without_spending_tokens_or_writing() {
    let f = Fixture::new().await;
    let private = room("private");
    let generation = spaces::info(f.shard.reader(), &private).await.unwrap().generation;
    let alice = f.token(ALICE, WORLD, NSID, Some("same-token"), now() + 60);
    let bob = f.token(BOB, &format!("{WORLD}#motet_tenor"), NSID, None, now() + 60);
    let before = f.shard.reader().get(keys::APPLIED).await.unwrap();
    let expected = (StatusCode::OK, json!({"generation": generation}));
    assert_eq!(f.get(&private, Some(&alice), None).await, expected);
    assert_eq!(f.get(&private, Some(&alice), None).await, expected);
    assert_eq!(f.get(&private, Some(&bob), None).await, expected);
    assert_eq!(f.shard.reader().get(keys::APPLIED).await.unwrap(), before);

    f.shard.run(RemoveAlice).await.unwrap().unwrap();
    let removed = f.shard.reader().get(keys::APPLIED).await.unwrap();
    assert_ne!(before, removed);
    assert_eq!(f.get(&private, Some(&alice), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.get(&private, Some(&bob), None).await, expected);
    assert_eq!(f.shard.reader().get(keys::APPLIED).await.unwrap(), removed);
}

/// A negative verdict cannot disclose Space existence or mistake public policy or a World key for a reader grant.
#[tokio::test]
async fn missing_deleted_denied_and_app_restricted_spaces_are_indistinguishable() {
    let f = Fixture::new().await;
    let alice = f.token(ALICE, WORLD, NSID, None, now() + 60);
    let outsider = f.token(OUTSIDE, WORLD, NSID, None, now() + 60);
    let missing = f.get(&room("missing"), Some(&alice), None).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(f.get(&room("deleted"), Some(&alice), None).await, missing);
    f.shard
        .run(PutRow(
            keys::space_info(&room("broken")),
            Bytes::from_static(b"invalid inventory row"),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        f.get(&room("broken"), Some(&alice), None).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(f.get(&room("restricted"), Some(&alice), None).await, missing);
    assert_eq!(f.get(&room("private"), Some(&outsider), None).await, missing);
    assert_eq!(f.get(&room("public"), Some(&outsider), None).await, missing);
    for issuer in [WORLD, OTHER_WORLD] {
        let token = f.token(issuer, WORLD, NSID, None, now() + 60);
        assert_eq!(f.get(&room("private"), Some(&token), None).await, missing);
    }
}

/// Method, target and expiry belong to the signed caller, not query strings or a past authorization decision.
#[tokio::test]
async fn service_auth_is_bound_to_the_exact_method_world_and_shard_clock() {
    let f = Fixture::new().await;
    let private = room("private");
    let expires = now() + 60;
    assert_eq!(f.get(&private, None, None).await.0, StatusCode::UNAUTHORIZED);
    for (audience, lxm) in [
        (OTHER_WORLD, NSID),
        (&format!("{WORLD}#atproto_pds"), NSID),
        (WORLD, "at.motet.pilot.play.getSceneControls"),
    ] {
        let token = f.token(ALICE, audience, lxm, None, expires);
        assert_eq!(f.get(&private, Some(&token), None).await.0, StatusCode::UNAUTHORIZED);
    }
    let token = f.token(ALICE, WORLD, NSID, None, expires);
    assert_eq!(
        f.get(&private, Some(&token), Some(("reader", BOB))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.get(&private, Some(&token), None).await.0, StatusCode::OK);
    f.shard
        .run(PutRow(
            keys::SERVICE_TOKEN_CLOCK.to_vec(),
            Bytes::copy_from_slice(&expires.to_be_bytes()),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.get(&private, Some(&token), None).await.0, StatusCode::UNAUTHORIZED);
}
