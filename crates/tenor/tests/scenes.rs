//! Public scene authority, signed records and replay through the XRPC boundary.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::key::{KeyData, KeyType, generate_key, sign, to_public};
use atproto_identity::model::{Document, VerificationMethod};
use atproto_space::space_repo::OpAction;
use atproto_space::storage::SpaceRepoStorage;
use atproto_testkit::highport::FakePlcDirectory;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_net::identity::DidResolver;
use motet_net::{Fetcher, Policy};
use motet_rules::world::{ReadBack, Refusal};
use motet_rules::{Cid, Did, RecordUri, SceneId, StrongRef};
use motet_tenor::admission::{FetchError, Fetched, Records};
use motet_tenor::identity::Hosting;
use motet_tenor::keys::{MasterKey, Purpose};
use motet_tenor::scenes::{OPEN_MEMBERS, OpenInput, OpenMembersScene};
use motet_tenor::shard::{self, Handle, Op, Options, Shard, Txn};
use motet_tenor::spaces::{self, ProfileInput, SpaceError, SpaceWrite};
use motet_tenor::store::keys;
use motet_tenor::world::{Status, WorldInfo};
use motet_tenor::{api, repo};
use object_store::ObjectStore;
use object_store::memory::InMemory;
use proptest::prelude::*;
use serde_json::{Value, json};
use tower::ServiceExt as _;

#[path = "fixtures/activity.rs"]
mod activity;

#[path = "fixtures/applications.rs"]
mod applications;

#[path = "fixtures/audit_space.rs"]
mod audit_space;

#[path = "fixtures/away.rs"]
mod away;

use audit_space::MarkAuditSpaceDeleted;

#[path = "fixtures/campaign.rs"]
mod campaign;

#[path = "fixtures/scene_tools.rs"]
mod scene_tools;

#[path = "fixtures/character_review.rs"]
mod character_review;

#[path = "fixtures/roster_consent.rs"]
mod roster_consent;

#[path = "fixtures/conversion.rs"]
mod conversion;

#[path = "fixtures/cutoff.rs"]
mod cutoff;

#[path = "fixtures/deletion.rs"]
mod deletion;

#[path = "fixtures/gm_roles.rs"]
mod gm_roles;
#[path = "fixtures/world_moderation.rs"]
mod world_moderation;

#[path = "fixtures/invited.rs"]
mod invited;

#[path = "fixtures/lore.rs"]
mod lore;
#[path = "fixtures/management.rs"]
mod management;

#[path = "fixtures/member_activity.rs"]
mod member_activity;

#[path = "fixtures/member_characters.rs"]
mod member_characters;

#[path = "fixtures/member_edit.rs"]
mod member_edit;

#[path = "fixtures/member_lore.rs"]
mod member_lore;

#[path = "fixtures/member_overview.rs"]
mod member_overview;

#[path = "fixtures/member_worlds.rs"]
mod member_worlds;

#[path = "fixtures/membership.rs"]
mod memberships;

#[path = "fixtures/private_admission.rs"]
mod private_admission;

#[path = "fixtures/public_scene.rs"]
mod public_scene;

#[path = "fixtures/turns.rs"]
mod turns;

const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const OWNER: &str = "did:plc:oooooooooooooooooooooooo";
const GM: &str = "did:plc:gm";
const PLAYER: &str = "did:plc:player";
const MEMBER: &str = "did:plc:member";
const LATE_APPLICANT: &str = "did:plc:llllllllllllllllllllllll";
const STRANGER: &str = "did:plc:ssssssssssssssssssssssss";
const OPEN: &str = "at.motet.pilot.play.openScene";
const SET_CAST: &str = "at.motet.pilot.play.setSceneCast";
const CLOSE: &str = "at.motet.pilot.play.closeScene";
const CONTROLS: &str = "at.motet.pilot.play.getSceneControls";
const ADMIT: &str = "at.motet.pilot.play.submitAdmission";
const SCENE: &str = "at.motet.pilot.scene";

#[derive(Clone, Default)]
struct AuthorRepos {
    scene: Arc<Mutex<String>>,
    character: Option<String>,
    aside: bool,
}

impl Records for AuthorRepos {
    fn fetch(&self, post: &StrongRef) -> impl Future<Output = Result<Option<Fetched>, FetchError>> + Send {
        let author = post.uri.as_str().split('/').nth(2).expect("post URI has an author");
        let scene = self.scene.lock().expect("fixture scene mutex is not poisoned").clone();
        std::future::ready(Ok(Some(Fetched {
            public: motet_tenor::admission::PublicFields::default(),
            register: if self.aside { "out-of-character" } else { "in-character" }.into(),
            character: self.character.clone(),
            member_character: None,
            roll: None,
            cid: post.cid.clone(),
            author: Did::new(author),
            world: Did::new(WORLD),
            scene: SceneId::new(scene),
        })))
    }
}

fn write(collection: &str, rkey: &str, value: &Value) -> SpaceWrite {
    SpaceWrite::create(collection, rkey, value).expect("fixture record encodes")
}

fn membership(actor: &str, roles: &[&str]) -> Value {
    json!({"$type":"group.opensocial.membership", "member": actor, "roles": roles, "createdAt": "2026-10-26T00:00:00Z"})
}

struct Setup {
    members_only: bool,
    profile: ProfileInput,
}

impl Op for Setup {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        txn.generate_key(&world, Purpose::Signing).expect("fixture signing key");
        txn.generate_key(&world, Purpose::Kem).expect("fixture KEM key");
        let info = WorldInfo {
            did: world.clone(),
            handle: "fixture.motet.test".into(),
            owner: Did::new(OWNER),
            epoch: 1,
            status: Status::Active,
            created: "2026-10-26T00:00:00Z".into(),
            document: Document {
                context: Vec::new(),
                id: WORLD.into(),
                also_known_as: Vec::new(),
                service: Vec::new(),
                verification_method: Vec::new(),
                extra: HashMap::new(),
            },
        };
        if self.members_only {
            motet_tenor::world::bootstrap_members_only(txn, &info, self.profile).await?;
        } else {
            txn.begin_world(world.clone(), 1).expect("fixture World begins once");
            txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
            repo::genesis(txn, &world).await?;
            spaces::bootstrap(txn, &world, &Did::new(OWNER), self.profile).await?;
        }
        let membership_for = |actor, role| {
            let mut roles = vec![role];
            if self.members_only {
                roles.push(spaces::WORLD_MEMBER_ROLE);
            }
            membership(actor, &roles)
        };
        spaces::write_as_world(
            txn,
            &spaces::world_space(&world, spaces::MEMBERS)?,
            vec![
                write("group.opensocial.role", "player", &json!({"displayName": "Player"})),
                write("group.opensocial.role", "member", &json!({"displayName": "Member"})),
                write("group.opensocial.membership", GM, &membership_for(GM, "gm")),
                write("group.opensocial.membership", PLAYER, &membership_for(PLAYER, "player")),
                write("group.opensocial.membership", MEMBER, &membership_for(MEMBER, "member")),
            ],
        )
        .await?;
        Ok(())
    }
}

struct UpdateMembers(Vec<SpaceWrite>);

impl Op for UpdateMembers {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS)?;
        spaces::write_as_world(txn, &members, self.0).await?;
        Ok(())
    }
}

struct CheckCast {
    scene: String,
    author: &'static str,
}

impl Op for CheckCast {
    type Output = Result<(), Refusal>;
    type Error = SpaceError;

    fn run(self, txn: &mut Txn<'_>) -> impl Future<Output = Result<Self::Output, SpaceError>> + Send {
        let post = ReadBack {
            post: StrongRef::new(
                RecordUri::new(format!("at://{}/at.motet.pilot.post/check", self.author)),
                Cid::new("fixture"),
            ),
            author: Did::new(self.author),
            scene: SceneId::new(self.scene),
        };
        std::future::ready(Ok(txn
            .world(&Did::new(WORLD))
            .expect("fixture World exists")
            .check(&post, None)))
    }
}

fn running(shard: Shard) -> Handle {
    shard::spawn(
        shard,
        Options {
            max_batch: 8,
            checkpoint_every: Duration::from_secs(3600),
        },
    )
}

struct Fixture {
    store: Arc<dyn ObjectStore>,
    handle: Option<Handle>,
    plc: FakePlcDirectory,
    hosting: Arc<Hosting>,
    fetcher: Fetcher,
    signing: KeyData,
    repos: AuthorRepos,
    members_play: bool,
    invited: Option<url::Url>,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_scene_policy(false).await
    }

    async fn public() -> Self {
        let profile = ProfileInput {
            public: true,
            ..ProfileInput::default()
        };
        Self::with_profile(false, profile).await
    }

    async fn with_scene_policy(members_only: bool) -> Self {
        Self::with_profile(members_only, ProfileInput::default()).await
    }

    async fn with_profile(members_only: bool, profile: ProfileInput) -> Self {
        Self::with_hosting(members_only, profile, false).await
    }

    async fn with_hosting(members_only: bool, profile: ProfileInput, writes: bool) -> Self {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let handle = running(
            Shard::open(Arc::clone(&store), "scenes", Arc::new(MasterKey::from_bytes(&[64; 32])))
                .await
                .expect("fresh scene shard opens"),
        );
        handle
            .run(Setup { members_only, profile })
            .await
            .expect("setup reaches writer")
            .expect("World bootstrap succeeds");
        let plc = FakePlcDirectory::start().await;
        let mut policy = Policy::default().allow_private();
        policy.timeout = Duration::from_secs(1);
        let fetcher = Fetcher::new(policy).expect("fixture network policy");
        let hosting = Arc::new(
            Hosting::new(
                &"https://tenor.motet.test".parse().expect("tenor origin"),
                vec![".motet.test".into()],
                plc.origin().into(),
                fetcher.clone(),
                Vec::new(),
            )
            .expect("hosting configuration")
            .with_members_world_writes(writes),
        );
        let signing = generate_key(KeyType::K256Private).expect("PDS signing key");
        for did in [OWNER, GM, PLAYER, MEMBER, STRANGER, LATE_APPLICANT] {
            let public = to_public(&signing).expect("public PDS key").to_string();
            let document = Document {
                context: Vec::new(),
                id: did.into(),
                also_known_as: Vec::new(),
                service: Vec::new(),
                verification_method: vec![VerificationMethod::Multikey {
                    id: format!("{did}#atproto"),
                    controller: did.into(),
                    public_key_multibase: public.strip_prefix("did:key:").expect("did:key").into(),
                    extra: HashMap::new(),
                }],
                extra: HashMap::new(),
            };
            plc.set_document(did, serde_json::to_value(document).expect("DID document"));
        }
        Self {
            store,
            handle: Some(handle),
            plc,
            hosting,
            fetcher,
            signing,
            repos: AuthorRepos::default(),
            members_play: false,
            invited: None,
        }
    }

    fn enable_conversion(&mut self, key: [u8; 32]) {
        self.members_play = true;
        self.hosting = Arc::new(
            Hosting::new(
                &"https://tenor.motet.test".parse().expect("tenor origin"),
                vec![".motet.test".into()],
                self.plc.origin().into(),
                self.fetcher.clone(),
                Vec::new(),
            )
            .expect("conversion host")
            .with_members_world_writes(true)
            .with_conversion_key(key),
        );
    }

    fn handle(&self) -> &Handle {
        self.handle.as_ref().expect("fixture shard is open")
    }

    async fn reopen(&mut self) {
        drop(self.handle.take());
        self.handle = Some(running(
            Shard::open(
                Arc::clone(&self.store),
                "scenes",
                Arc::new(MasterKey::from_bytes(&[64; 32])),
            )
            .await
            .expect("scene shard reopens from its log"),
        ));
    }

    fn router(&self) -> axum::Router {
        self.router_for(self.repos.clone())
    }

    fn router_for(&self, records: impl Records + 'static) -> axum::Router {
        let resolver = Arc::new(DidResolver::new(self.fetcher.clone(), self.plc.origin()));
        let state = Arc::new(api::State {
            shard: self.handle().clone(),
            records,
            hosting: Arc::clone(&self.hosting),
        });
        if let Some(provider) = &self.invited {
            let limits = motet_xrpc::limits::Limits::new(8, 1, Duration::from_secs(10), None);
            return api::served_router_with_invited_players(state, provider.clone(), limits)
                .expect("invited production router");
        }
        let audience = self.hosting.audience().to_owned();
        let authenticate = motet_xrpc::service_auth::authenticate(
            resolver,
            Arc::new(move |aud| api::accepts_audience(aud, &audience)),
        );
        if self.members_play {
            api::router_with_members_scene_reader(state, authenticate)
        } else {
            api::router(state, authenticate)
        }
        .expect("the scene registry builds")
    }

    fn token(&self, issuer: &str, audience: &str, method: &str) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
        self.token_at(issuer, audience, method, now)
    }

    fn token_at(&self, issuer: &str, audience: &str, method: &str, issued_at: u64) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256K","typ":"JWT"}"#);
        let claims = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({
                "iss": issuer, "aud": audience, "lxm": method, "iat": issued_at, "exp": issued_at + 60,
                "jti": atproto_record::tid::Tid::new().to_string(),
            }))
            .expect("claims"),
        );
        let input = format!("{header}.{claims}");
        let signature = sign(&self.signing, input.as_bytes()).expect("PDS signs service token");
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    async fn post_token(&self, method: &str, body: Value, token: &str) -> (StatusCode, Value) {
        Self::send(self.router(), method, body, token).await
    }

    async fn send(router: axum::Router, method: &str, body: Value, token: &str) -> (StatusCode, Value) {
        let request = Request::post(format!("/xrpc/{method}"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&body).expect("request JSON")))
            .expect("request");
        response(router.oneshot(request).await.expect("router response")).await
    }

    async fn post(&self, method: &str, body: Value, actor: &str) -> (StatusCode, Value) {
        self.post_token(method, body, &self.token(actor, WORLD, method)).await
    }

    async fn open_members(&self, body: Value, token: &str) -> Result<Value, motet_xrpc::XrpcError> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs();
        let resolver = DidResolver::new(self.fetcher.clone(), self.plc.origin());
        let caller = motet_xrpc::service_auth::verify(token, &resolver, |aud| aud == WORLD, OPEN_MEMBERS, now)
            .await
            .expect("signed fixture caller");
        let input: OpenInput = serde_json::from_value(body).expect("writer input has the fixture shape");
        let operation = OpenMembersScene::new(caller, input)?;
        self.handle()
            .run(operation)
            .await
            .expect("writer response")
            .map(|result| serde_json::to_value(result).expect("scene result serializes"))
    }

    async fn reader_access(&self, space: &str, actor: &str) -> (StatusCode, Value) {
        let method = "at.motet.pilot.tenor.checkReaderAccess";
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("space", space)
            .finish();
        let req = Request::get(format!("/xrpc/{method}?{query}"))
            .header("authorization", format!("Bearer {}", self.token(actor, WORLD, method)))
            .body(Body::empty())
            .expect("reader check request");
        response(self.router().oneshot(req).await.expect("reader access response")).await
    }

    async fn controls(&self, world: &str, token: &str) -> (StatusCode, Value) {
        let request = Request::get(format!("/xrpc/{CONTROLS}?world={world}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("controls query");
        response(self.router().oneshot(request).await.expect("controls response")).await
    }

    async fn public_scene(&self, scene: &str) -> (StatusCode, Value) {
        let path = format!("/xrpc/com.atproto.repo.getRecord?repo={WORLD}&collection={SCENE}&rkey={scene}");
        let request = Request::get(path).body(Body::empty()).expect("record query");
        response(self.router().oneshot(request).await.expect("record response")).await
    }

    async fn get_scene(&self, scene: &str) -> Value {
        let (status, body) = self.public_scene(scene).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn audit(&self) -> Vec<Value> {
        let world = Did::new(WORLD);
        let gms = spaces::world_space(&world, spaces::GMS).expect("GM Space URI");
        spaces::storage::ReadStorage::new(self.handle().reader(), &world)
            .list_records(&gms, "at.motet.pilot.audit", None, 100, true)
            .await
            .expect("audit records")
            .records
            .into_iter()
            .map(|row| atproto_dasl::from_slice_to_json(&row.value).expect("audit DRISL"))
            .collect()
    }

    async fn admin(&self, writes: Vec<SpaceWrite>) {
        self.handle()
            .run(UpdateMembers(writes))
            .await
            .expect("authority update reaches shard")
            .expect("authority records validate");
    }

    async fn grant_open(&self, role: &str) {
        let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).expect("members Space URI");
        let row = spaces::record(self.handle().reader(), &members, "group.opensocial.permissions", "self")
            .await
            .expect("permissions read")
            .expect("bootstrap permissions");
        let mut permissions = atproto_dasl::from_slice_to_json(&row.value).expect("permissions DRISL");
        permissions
            .get_mut("grants")
            .and_then(Value::as_array_mut)
            .expect("grants array")
            .push(json!({
                "role":role, "assignable":[], "scopes":["rpc:at.motet.pilot.play.openScene"]
            }));
        let mut updated = write("group.opensocial.permissions", "self", &permissions);
        updated.action = OpAction::Update;
        self.admin(vec![updated]).await;
    }

    async fn admit(&self, scene: &str, actor: &str, op: &str) -> Value {
        scene.clone_into(&mut self.repos.scene.lock().expect("fixture scene mutex"));
        let cid = atproto_dasl::cid::compute_cid(op.as_bytes()).to_string();
        let (status, body) = self
            .post(
                ADMIT,
                json!({
                    "world": WORLD, "op": op,
                    "post": {"uri":format!("at://{actor}/at.motet.pilot.post/{op}"), "cid":cid}
                }),
                actor,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

async fn response(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("response body");
    (status, serde_json::from_slice(&body).expect("JSON response"))
}

/// A character is not an implicit invitation. An old editor must not erase a
/// returning player's roles, nor may a later cast change turn a refusal into a place.
#[tokio::test]
async fn only_assigned_characters_can_speak_for_a_cast_player() {
    let mut f = Fixture::new().await;
    let card = |did: &str, key: &str| format!("at://{did}/at.motet.pilot.character/{key}");
    let first = card(PLAYER, "3jzfcijpj2z2a");
    let second = card(PLAYER, "3jzfcijpj2z2b");
    let other = card(MEMBER, "3jzfcijpj2z2c");
    let mut input = json!({"op":"cast","world":WORLD,"title":"Harbour","cast":[PLAYER,MEMBER]});
    for invalid in [
        Value::Null,
        json!([first, first]),
        json!([card(STRANGER, "3jzfcijpj2z2d")]),
        json!([card(PLAYER, "not-a-tid")]),
        json!([format!("at://{PLAYER}/at.motet.pilot.post/3jzfcijpj2z2a")]),
    ] {
        input["characters"] = invalid;
        assert_eq!(f.post(OPEN, input.clone(), GM).await.0, StatusCode::BAD_REQUEST);
    }
    input["characters"] = json!([first, other, second]);
    let (status, opened) = f.post(OPEN, input, GM).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let scene = opened["scene"].as_str().unwrap();
    let refused = f.admit(scene, PLAYER, "no-role").await;
    assert_eq!(refused["reason"], "InvalidCharacter");
    assert_eq!(f.admit(scene, GM, "narrator").await["seq"], 0);
    f.repos.aside = true;
    assert_eq!(f.admit(scene, PLAYER, "aside").await["status"], "admitted");
    f.repos.character = Some(second.clone());
    assert_eq!(f.admit(scene, PLAYER, "aside-role").await["reason"], "InvalidCharacter");
    f.repos.aside = false;
    assert_eq!(f.admit(scene, PLAYER, "second").await["status"], "admitted");
    assert_eq!(f.admit(scene, GM, "borrowed").await["reason"], "InvalidCharacter");

    let edit = json!({"op":"legacy","world":WORLD,"scene":scene,"cast":[PLAYER],"swapRecord":opened["cid"]});
    let (status, changed) = f.post(SET_CAST, edit, GM).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    let record = f.get_scene(scene).await;
    assert_eq!(record["value"]["characters"], json!([first, second]));
    let mut clear = json!({"op":"clear","world":WORLD,"scene":scene,"cast":[PLAYER],"swapRecord":changed["cid"],"characters":[other]});
    assert_eq!(f.post(SET_CAST, clear.clone(), GM).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(f.get_scene(scene).await, record);
    clear["characters"] = json!([]);
    assert_eq!(f.post(SET_CAST, clear, GM).await.0, StatusCode::OK);
    f.reopen().await;
    f.repos.character = None;
    assert_eq!(f.admit(scene, PLAYER, "no-role").await, refused);
    assert_eq!(f.admit(scene, PLAYER, "after-clear").await["status"], "admitted");
}

const MEMBERS_SPACE_TYPE: &str = "at.motet.pilot.space.membersScene";
const WRITE_MEMBERSHIP: &str = "group.opensocial.membership";

fn private_input(op: &str) -> Value {
    json!({"world": WORLD, "op": op, "title": "Members' unpublished scene", "cast": [PLAYER]})
}

/// The explicit operation commits one Space and one rules scene without emitting public data.
/// Catches mode changes on retry or a public route accepting its record key.
#[tokio::test]
async fn members_scene_stays_out_of_public_repo_and_firehose_across_retry() {
    let mut f = Fixture::with_scene_policy(true).await;
    let world = Did::new(WORLD);
    let request = private_input("members-open");
    let reader = f.handle().reader();
    let head = repo::head(reader, &world)
        .await
        .expect("public repo reads")
        .expect("World repo exists")
        .cid;
    let events = reader
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public firehose scan");
    assert!(!f.post(OPEN, request.clone(), GM).await.0.is_success());
    // The members-only writer cannot silently accept an unverified public placement.
    let mut placed = request.clone();
    placed["location"] = "3jzfcijpj2z2a".into();
    assert!(matches!(
        f.open_members(placed, &f.token(GM, WORLD, OPEN_MEMBERS)).await,
        Err(motet_xrpc::XrpcError::InvalidRequest(_))
    ));
    assert!(
        f.open_members(request.clone(), &f.token(MEMBER, WORLD, OPEN_MEMBERS))
            .await
            .is_err()
    );
    let token = f.token(GM, WORLD, OPEN_MEMBERS);
    let created = f
        .open_members(request.clone(), &token)
        .await
        .expect("members scene opens");
    let scene = created["scene"].as_str().expect("scene result has a key");
    let space: atproto_space::SpaceUri = format!("at:space/{WORLD}/{MEMBERS_SPACE_TYPE}/{scene}")
        .parse()
        .expect("scene URI");
    let row = spaces::record(reader, &space, SCENE, scene)
        .await
        .expect("scene record reads")
        .expect("scene record exists");
    assert_eq!(created["cid"], row.cid);
    assert_eq!(created["uri"], format!("{space}/{WORLD}/{SCENE}/{scene}"));
    let record = atproto_dasl::from_slice_to_json(&row.value).expect("signed record is DRISL");
    assert_eq!(record["title"], request["title"]);
    assert_eq!(record["cast"], json!([GM, PLAYER]));
    assert_scene_audiences(&f, scene, &space).await;
    let missing = f.public_scene(scene).await;
    assert_eq!(missing.0, StatusCode::BAD_REQUEST);
    assert_eq!(missing.1["error"], "RecordNotFound");
    let (status, collision) = f.post(OPEN, request.clone(), GM).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(collision["error"], "Forbidden");
    assert!(collision.get("uri").is_none());
    for (method, body) in [
        (OPEN, request.clone()),
        (
            SET_CAST,
            json!({"world": WORLD, "scene": scene, "op":"cast","cast":[],"swapRecord":row.cid}),
        ),
        (
            CLOSE,
            json!({"world": WORLD, "scene": scene, "op":"close","swapRecord":row.cid}),
        ),
        (
            "com.atproto.repo.createRecord",
            json!({"repo":WORLD,"collection":SCENE,"rkey":scene,"record":record}),
        ),
    ] {
        assert!(!f.post(method, body, OWNER).await.0.is_success(), "{method}");
    }
    reject_public_author_post(&f, scene, &space).await;
    assert!(f.open_members(request.clone(), &token).await.is_err());
    f.reopen().await;
    let retry = f
        .open_members(request.clone(), &f.token(GM, WORLD, OPEN_MEMBERS))
        .await
        .expect("operation succeeds");
    assert_eq!(retry, created);
    let mut other = request;
    other["title"] = "changed".into();
    assert!(f.open_members(other, &f.token(GM, WORLD, OPEN_MEMBERS)).await.is_err());
    assert!(!f.public_scene(scene).await.0.is_success());
    let reader = f.handle().reader();
    assert_eq!(
        repo::head(reader, &world)
            .await
            .expect("public repo reads")
            .expect("World repo exists")
            .cid,
        head
    );
    assert_eq!(
        reader
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("public firehose scan"),
        events
    );
    let audit = f.audit().await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["subject"], created["uri"]);
}

async fn assert_scene_audiences(f: &Fixture, scene: &str, space: &atproto_space::SpaceUri) {
    let reader = f.handle().reader();
    assert!(
        spaces::access(reader, space, Some(MEMBER))
            .await
            .expect("Space access reads")
            .read
    );
    assert!(
        !spaces::access(reader, space, None)
            .await
            .expect("Space access reads")
            .read
    );
    assert!(
        f.handle()
            .run(CheckCast {
                scene: scene.into(),
                author: PLAYER
            })
            .await
            .expect("writer response")
            .expect("rules cast check")
            .is_ok()
    );
    assert_eq!(
        f.handle()
            .run(CheckCast {
                scene: scene.into(),
                author: MEMBER
            })
            .await
            .expect("writer response")
            .expect("rules cast check"),
        Err(Refusal::NotInCast)
    );
}

async fn reject_public_author_post(f: &Fixture, scene: &str, space: &atproto_space::SpaceUri) {
    let post = json!({"world":WORLD,"op":"public-submission","post":{
        "uri":format!("at://{PLAYER}/at.motet.pilot.post/public-submission"),
        "cid":atproto_dasl::cid::compute_cid(b"public author record").to_string(),
    }});
    scene.clone_into(&mut f.repos.scene.lock().expect("fixture scene mutex"));
    for _ in 0..2 {
        assert_eq!(f.post(ADMIT, post.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    }
    let automatic = motet_tenor::admission::admit(
        f.handle(),
        &f.repos,
        motet_tenor::admission::Request {
            op: motet_rules::OperationId::new("public-ingestion"),
            world: Did::new(WORLD),
            post: StrongRef {
                uri: motet_rules::RecordUri::new(format!("at://{PLAYER}/at.motet.pilot.post/public-submission")),
                cid: motet_rules::Cid::new(atproto_dasl::cid::compute_cid(b"public author record").to_string()),
            },
            replaces: None,
        },
    )
    .await;
    assert!(matches!(
        automatic,
        Err(motet_tenor::admission::AdmitError::Space(SpaceError::NotAuthorized))
    ));
    let cast_write = json!({"repo":WORLD,"space":space.to_string(),"collection":"at.motet.pilot.post",
    "rkey":atproto_record::tid::Tid::new().to_string(),"record":{
        "$type":"at.motet.pilot.post","world":WORLD,"scene":scene,"body":"not a World post",
        "register":"out-of-character","createdAt":"2026-10-26T00:00:00Z"
    }});
    assert!(
        !f.post("com.atproto.space.createRecord", cast_write, PLAYER)
            .await
            .0
            .is_success()
    );
}

/// Current signed members read even when they are not cast or not yet joined at creation.
/// Catches snapshot ACLs, unsigned widening of access, and strip-role updates.
#[tokio::test]
async fn members_scene_reads_follow_signed_current_memberships() {
    let f = Fixture::with_scene_policy(true).await;
    let created = f
        .open_members(private_input("join"), &f.token(GM, WORLD, OPEN_MEMBERS))
        .await
        .expect("operation succeeds");
    let scene = created["scene"].as_str().expect("scene result has a key");
    let space = format!("at:space/{WORLD}/{MEMBERS_SPACE_TYPE}/{scene}");
    let world = Did::new(WORLD);
    let members = spaces::world_space(&world, spaces::MEMBERS).expect("roster URI");
    let reader = f.handle().reader();
    let target: atproto_space::SpaceUri = space.parse().expect("scene URI");
    let roster = members.to_string();
    for (account, status) in [
        (MEMBER, StatusCode::OK),
        (PLAYER, StatusCode::OK),
        (STRANGER, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(f.reader_access(&space, account).await.0, status);
        assert_eq!(f.reader_access(&roster, account).await.0, status);
        assert!(
            !spaces::access(reader, &target, Some(account))
                .await
                .expect("Space access reads")
                .write
        );
        assert!(
            !spaces::access(reader, &members, Some(account))
                .await
                .expect("Space access reads")
                .write
        );
    }
    let change = |roles| {
        json!({"repo": WORLD, "space": members.to_string(), "collection": WRITE_MEMBERSHIP,
        "rkey": STRANGER, "record": membership(STRANGER, roles)})
    };
    let create = "com.atproto.space.createRecord";
    assert!(!f.post(create, change(&[]), OWNER).await.0.is_success());
    let (status, body) = f.post(create, change(&[spaces::WORLD_MEMBER_ROLE]), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let grant = spaces::access(reader, &target, Some(STRANGER))
        .await
        .expect("Space access reads");
    assert!(grant.read && !grant.write);
    assert_eq!(f.reader_access(&space, STRANGER).await.0, StatusCode::OK);
    assert_eq!(f.reader_access(&roster, STRANGER).await.0, StatusCode::OK);
    assert!(
        !spaces::access(reader, &members, None)
            .await
            .expect("Space access reads")
            .read
    );
    let generation = spaces::info(reader, &target)
        .await
        .expect("scene Space exists")
        .generation;
    let index = spaces::record(reader, &members, "group.opensocial.space", &generation)
        .await
        .expect("roster record reads")
        .expect("scene has a signed roster index");
    let index = atproto_dasl::from_slice_to_json(&index.value).expect("signed record is DRISL");
    assert_eq!(index["space"], space);
    assert!(
        !f.post("com.atproto.space.putRecord", change(&[]), OWNER)
            .await
            .0
            .is_success()
    );
    let remove = "com.atproto.space.deleteRecord";
    let delete_role = json!({"repo":WORLD,"space":members.to_string(),"collection":"group.opensocial.role",
        "rkey":spaces::WORLD_MEMBER_ROLE});
    assert!(!f.post(remove, delete_role, OWNER).await.0.is_success());
    let access = spaces::record(reader, &target, "group.opensocial.access", "self")
        .await
        .expect("authority state reached")
        .expect("authority record exists");
    let mut access = atproto_dasl::from_slice_to_json(&access.value).expect("signed record is DRISL");
    access["public"] = true.into();
    let widen =
        json!({"repo":WORLD,"space":space,"collection":"group.opensocial.access","rkey":"self","record":access});
    let (status, error) = f.post("com.atproto.space.putRecord", widen, OWNER).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(
        error["message"]
            .as_str()
            .expect("access failure reports a message")
            .contains("keeps its members-only access")
    );
    assert!(
        !spaces::access(reader, &target, None)
            .await
            .expect("Space access reads")
            .read
    );
    let eject = json!({"repo":WORLD,"space":members.to_string(),"collection":WRITE_MEMBERSHIP,"rkey":STRANGER});
    let (status, body) = f.post(remove, eject, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.reader_access(&space, STRANGER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.reader_access(&roster, STRANGER).await.0, StatusCode::NOT_FOUND);
}

struct AuthorityVersion(Did);

impl Op for AuthorityVersion {
    type Output = u64;
    type Error = SpaceError;

    fn run(self, txn: &mut Txn<'_>) -> impl Future<Output = Result<u64, SpaceError>> + Send {
        std::future::ready(
            txn.world(&self.0)
                .map(motet_rules::world::World::authority_rev)
                .ok_or(SpaceError::NotFound),
        )
    }
}

/// A failed audit cannot leave a scene, Space index, cast decision or retry receipt behind.
#[tokio::test]
async fn members_scene_audit_failure_rolls_back_the_writer() {
    let f = Fixture::with_scene_policy(true).await;
    let world = Did::new(WORLD);
    f.handle()
        .run(MarkAuditSpaceDeleted(world.clone()))
        .await
        .expect("authority state reached")
        .expect("authority record exists");
    let reader = f.handle().reader();
    let spaces_before = reader.scan(b"s/", None, usize::MAX).await.expect("Space state scan");
    let rules_before = f
        .handle()
        .run(AuthorityVersion(world.clone()))
        .await
        .expect("writer response")
        .expect("rules state exists");
    let events_before = reader
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public firehose scan");
    let request = private_input("rollback");
    let token = f.token(GM, WORLD, OPEN_MEMBERS);
    for _ in 0..2 {
        let error = f
            .open_members(request.clone(), &token)
            .await
            .expect_err("failed audit aborts the scene");
        assert!(matches!(error, motet_xrpc::XrpcError::NotFound));
    }
    assert_eq!(
        reader.scan(b"s/", None, usize::MAX).await.expect("Space state scan"),
        spaces_before
    );
    assert_eq!(
        f.handle()
            .run(AuthorityVersion(world.clone()))
            .await
            .expect("writer response")
            .expect("rules state exists"),
        rules_before
    );
    assert_eq!(
        reader
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("public firehose scan"),
        events_before
    );
    assert!(
        reader
            .get(&keys::scene_operation(&world, &Did::new(GM), "rollback"))
            .await
            .expect("operation reaches state")
            .is_none()
    );
}

/// Invalid signed Space data must undo World birth and not leave an opt-in marker.
#[tokio::test]
async fn failed_members_world_bootstrap_leaves_no_marker_or_world_state() {
    let world = Did::new(WORLD);
    let store = Arc::new(InMemory::new());
    let handle = running(
        Shard::open(store, "failed-bootstrap", Arc::new(MasterKey::from_bytes(&[64; 32])))
            .await
            .expect("operation reaches state"),
    );
    let result = handle
        .run(Setup {
            members_only: true,
            profile: ProfileInput {
                display_name: Some("x".repeat(2_000)),
                ..ProfileInput::default()
            },
        })
        .await
        .expect("operation succeeds");
    assert!(matches!(result, Err(SpaceError::Repo(_))));
    let reader = handle.reader();
    assert!(
        reader
            .get(&keys::members_only_scenes(&world))
            .await
            .expect("state read succeeds")
            .is_none()
    );
    assert!(
        reader
            .get(&keys::world_info(&world))
            .await
            .expect("state read succeeds")
            .is_none()
    );
    assert!(repo::head(reader, &world).await.expect("state read succeeds").is_none());
    assert_eq!(
        spaces::list_spaces(reader, &world)
            .await
            .expect("state read succeeds")
            .len(),
        0
    );
    assert!(matches!(
        handle.run(AuthorityVersion(world)).await.expect("state read succeeds"),
        Err(SpaceError::NotFound)
    ));
}

/// Profile visibility and role IDs are not consent to switch an existing World.
/// Catches opting a legacy World in after any public scene can exist.
#[tokio::test]
async fn private_profile_does_not_opt_a_legacy_world_into_members_scenes() {
    let f = Fixture::new().await;
    assert!(matches!(
        f.handle()
            .run(Setup {
                members_only: true,
                profile: ProfileInput::default()
            })
            .await
            .expect("operation reaches state"),
        Err(SpaceError::Conflict)
    ));
    assert!(
        f.open_members(private_input("legacy"), &f.token(GM, WORLD, OPEN_MEMBERS))
            .await
            .is_err()
    );
    assert_eq!(f.post(OPEN, private_input("legacy"), GM).await.0, StatusCode::OK);
}

/// A scene receipt is retryable with a fresh JWT, but a spent JWT never
/// authorizes another body or a receipt after restart. Catches replay before
/// the receipt check and a ledger omitted from durable shard effects.
#[tokio::test]
async fn scene_retry_requires_fresh_signed_token_even_after_shard_replay() {
    let mut f = Fixture::new().await;
    let body = json!({"op":"one-use","world":WORLD,"title":"Original","cast":[MEMBER]});
    let signed = f.token(GM, WORLD, OPEN);
    let (status, opened) = f.post_token(OPEN, body.clone(), &signed).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let changed = json!({"op":"another-op","world":WORLD,"title":"Forged"});
    assert_eq!(
        f.post_token(OPEN, changed.clone(), &signed).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post_token(OPEN, body.clone(), &signed).await.0, StatusCode::FORBIDDEN);
    f.reopen().await;
    assert_eq!(f.post_token(OPEN, body.clone(), &signed).await.0, StatusCode::FORBIDDEN);
    let (status, receipt) = f.post(OPEN, body, GM).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt, opened);
    let (status, another) = f.post(OPEN, changed, GM).await;
    assert_eq!(status, StatusCode::OK, "{another}");
    assert_ne!(another["scene"], opened["scene"]);
    assert_eq!(f.audit().await.len(), 2);
}

/// The signed issuer and its live role decide permission, not a body field or
/// a previously issued token. Catches broad grants and stale membership caches.
#[tokio::test]
async fn scene_open_uses_verified_issuer_current_exact_grant_and_adds_the_opener() {
    let f = Fixture::new().await;
    let body = json!({"op":"player-open","world":WORLD,"title":"A public scene","cast":[MEMBER],"actor":OWNER});
    let member = f.token(MEMBER, WORLD, OPEN);
    assert_eq!(f.post_token(OPEN, body.clone(), &member).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(OPEN, body.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let wrong_method = f.token(OWNER, WORLD, CLOSE);
    assert_eq!(
        f.post_token(OPEN, body.clone(), &wrong_method).await.0,
        StatusCode::UNAUTHORIZED
    );
    let wrong_audience = f.token(OWNER, "did:web:elsewhere.example#motet_tenor", OPEN);
    assert_eq!(
        f.post_token(OPEN, body.clone(), &wrong_audience).await.0,
        StatusCode::UNAUTHORIZED
    );
    let wrong_world = f.token(OWNER, "did:plc:another", OPEN);
    assert_eq!(
        f.post_token(OPEN, body.clone(), &wrong_world).await.0,
        StatusCode::FORBIDDEN,
        "a signed token for one World cannot target another"
    );
    assert_eq!(
        f.post_token(
            OPEN,
            json!({"op":"unknown","world":"did:plc:another","title":"Unknown"}),
            &wrong_world
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "an unhosted World does not expose its existence"
    );
    assert_eq!(f.post(OPEN, body.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.audit().await, [] as [Value; 0]);

    f.grant_open("player").await;
    let token = f.token(PLAYER, &format!("{WORLD}#motet_tenor"), OPEN);
    let (status, opened) = f.post_token(OPEN, body.clone(), &token).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let scene = opened["scene"].as_str().expect("scene key");
    let record = f.get_scene(scene).await;
    assert_eq!(record["uri"], opened["uri"]);
    assert_eq!(record["cid"], opened["cid"]);
    assert_eq!(record["value"]["cast"], json!([MEMBER, PLAYER]));
    assert_eq!(record["value"]["state"], "open");
    assert_eq!(
        f.post(
            SET_CAST,
            json!({"op":"player-set","world":WORLD,"scene":scene,"cast":[PLAYER],"swapRecord":opened["cid"]}),
            PLAYER
        )
        .await
        .0,
        StatusCode::FORBIDDEN,
        "an openScene grant must not permit cast changes"
    );
    let audits = f.audit().await;
    assert!(
        audits
            .iter()
            .any(|a| a["actor"] == PLAYER && a["action"] == OPEN && a["subject"] == opened["uri"])
    );

    let mut revoked = write("group.opensocial.membership", PLAYER, &membership(PLAYER, &["member"]));
    revoked.action = OpAction::Update;
    f.admin(vec![revoked]).await;
    assert_eq!(
        f.post_token(OPEN, json!({"op":"stale","world":WORLD,"title":"stale"}), &token)
            .await
            .0,
        StatusCode::FORBIDDEN,
        "the same valid token loses the revoked role immediately"
    );
    assert_eq!(
        f.post_token(OPEN, body, &token).await.0,
        StatusCode::FORBIDDEN,
        "a recorded result cannot bypass a revoked role"
    );
}

async fn assert_open_retry_contract(f: &Fixture, open_body: &Value, opened: &Value, scene: &str) {
    let (retry_status, retry) = f.post(OPEN, open_body.clone(), GM).await;
    assert_eq!(retry_status, StatusCode::OK);
    assert_eq!(retry, *opened, "an uncertain opening returns its first scene and CID");
    assert_eq!(
        f.post(OPEN, json!({"op":"gm-open","world":WORLD,"title":"different"}), GM)
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "an operation ID cannot name a different body"
    );
    assert_eq!(
        f.post(
            SET_CAST,
            json!({
                "op":"gm-open", "world":WORLD, "scene":scene, "cast":[PLAYER], "swapRecord":opened["cid"]
            }),
            GM
        )
        .await
        .0,
        StatusCode::BAD_REQUEST,
        "operation IDs cannot be reused across scene methods"
    );
}

/// Published cast and rules must move together and survive a restart. Catches a
/// repo-only cast change, a rules-only closure, and unreplayed rule commands.
#[tokio::test]
async fn public_cast_and_closure_govern_admission_before_and_after_replay() {
    let mut f = Fixture::new().await;
    let open_body = json!({"op":"gm-open","world":WORLD,"title":"The Reach","cast":[MEMBER]});
    let (status, opened) = f.post(OPEN, open_body.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let scene = opened["scene"].as_str().expect("scene key").to_owned();
    let initial = f.get_scene(&scene).await;
    assert_eq!(initial["value"]["cast"], json!([GM, MEMBER]));
    assert_eq!(initial["value"]["openedBy"], GM);
    assert_open_retry_contract(&f, &open_body, &opened, &scene).await;
    assert_eq!(f.admit(&scene, GM, "before-gm").await["status"], "admitted");
    assert_eq!(f.admit(&scene, MEMBER, "before-member").await["status"], "admitted");
    let refused = f.admit(&scene, PLAYER, "before-player").await;
    assert_eq!(
        (refused["status"].as_str(), refused["reason"].as_str()),
        (Some("refused"), Some("NotInCast"))
    );

    let cast_body = json!({"op":"gm-cast","world":WORLD,"scene":scene,"cast":[PLAYER],"swapRecord":opened["cid"]});
    let (status, changed) = f.post(SET_CAST, cast_body.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    let record = f.get_scene(&scene).await;
    assert_eq!(record["cid"], changed["cid"]);
    assert_eq!(
        record["value"]["cast"],
        json!([GM, PLAYER]),
        "the opener remains in the replacement cast"
    );
    assert_eq!(
        f.post(SET_CAST, cast_body.clone(), GM).await.1,
        changed,
        "a retry cannot fail its own swap"
    );
    let stale = f
        .post(
            SET_CAST,
            json!({"op":"stale-cast","world":WORLD,"scene":scene,"cast":[MEMBER],"swapRecord":opened["cid"]}),
            GM,
        )
        .await;
    assert_eq!(stale.1["error"], "InvalidSwap");
    assert_eq!(
        f.get_scene(&scene).await,
        record,
        "a stale cast change must not overwrite the current record"
    );
    assert_eq!(f.admit(&scene, PLAYER, "after-player").await["status"], "admitted");
    assert_eq!(f.admit(&scene, GM, "after-gm").await["status"], "admitted");
    assert_eq!(f.admit(&scene, MEMBER, "after-member").await["reason"], "NotInCast");

    f.reopen().await;
    assert_eq!(f.get_scene(&scene).await, record);
    assert_eq!(
        f.post(OPEN, open_body, GM).await.1,
        opened,
        "the opening receipt survives replay"
    );
    assert_eq!(
        f.post(SET_CAST, cast_body, GM).await.1,
        changed,
        "the cast receipt survives replay"
    );
    assert_eq!(f.admit(&scene, MEMBER, "replay-member").await["reason"], "NotInCast");
    assert_eq!(f.admit(&scene, PLAYER, "replay-player").await["status"], "admitted");
    let close_body = json!({"op":"gm-close","world":WORLD,"scene":scene,"swapRecord":record["cid"]});
    let (status, closed) = f.post(CLOSE, close_body.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{closed}");
    let final_record = f.get_scene(&scene).await;
    assert_eq!(final_record["cid"], closed["cid"]);
    assert_eq!(final_record["value"]["state"], "closed");
    assert_eq!(final_record["value"]["cast"], json!([GM, PLAYER]));
    assert_eq!(f.admit(&scene, PLAYER, "closed-player").await["reason"], "SceneClosed");
    assert_eq!(
        f.post(
            SET_CAST,
            json!({"op":"closed-cast","world":WORLD,"scene":scene,"cast":[MEMBER],"swapRecord":closed["cid"]}),
            GM
        )
        .await
        .1["error"],
        "SceneClosed"
    );
    f.reopen().await;
    assert_eq!(f.get_scene(&scene).await, final_record);
    assert_eq!(
        f.post(CLOSE, close_body, GM).await.1,
        closed,
        "the closure receipt survives replay"
    );
    assert_eq!(f.admit(&scene, PLAYER, "replay-closed").await["reason"], "SceneClosed");
    let audits = f.audit().await;
    for action in [OPEN, SET_CAST, CLOSE] {
        assert_eq!(
            audits
                .iter()
                .filter(|a| a["actor"] == GM && a["action"] == action && a["subject"] == opened["uri"])
                .count(),
            1,
            "successful retries do not duplicate scene audits"
        );
    }
}

/// If attribution cannot be written, neither the public record nor the rules
/// may change. Catches committing the scene before a failing audit append.
#[tokio::test]
async fn audit_failure_rolls_back_the_public_record_and_cast_decision() {
    let f = Fixture::new().await;
    let (status, opened) = f
        .post(
            OPEN,
            json!({
                "op":"audit-open", "world":WORLD, "title":"Audited", "cast":[MEMBER]
            }),
            GM,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let scene = opened["scene"].as_str().expect("scene key").to_owned();
    let before = f.get_scene(&scene).await;
    f.handle()
        .run(MarkAuditSpaceDeleted(Did::new(WORLD)))
        .await
        .expect("damaged state fixture reaches writer")
        .expect("audit Space is marked deleted");
    let (status, _) = f
        .post(
            SET_CAST,
            json!({
                "op":"audit-cast", "world":WORLD, "scene":scene, "cast":[PLAYER], "swapRecord":opened["cid"]
            }),
            GM,
        )
        .await;
    assert_ne!(status, StatusCode::OK);
    assert_eq!(f.get_scene(&scene).await, before);
    let member = f
        .handle()
        .run(CheckCast {
            scene: scene.clone(),
            author: MEMBER,
        })
        .await
        .expect("check reaches writer")
        .expect("World is readable");
    let player = f
        .handle()
        .run(CheckCast { scene, author: PLAYER })
        .await
        .expect("check reaches writer")
        .expect("World is readable");
    assert_eq!(member, Ok(()));
    assert_eq!(player, Err(Refusal::NotInCast));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    /// Discovery agrees with writes across role combinations and independent grants.
    /// Catches hard-coded GM checks, merging another role's grants, or granting both controls together.
    #[test]
    fn scene_controls_match_mutations_for_generated_roles_and_grants(
        roles in 0_u8..4,
        player_grants in 0_u8..4,
        member_grants in 0_u8..4,
    ) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let f = Fixture::new().await;
            let mut opened = Vec::with_capacity(2);
            for op in ["cast-target", "close-target"] {
                let (status, scene) = f.post(OPEN, json!({"op":op,"world":WORLD,"title":op}), OWNER).await;
                assert_eq!(status, StatusCode::OK, "{scene}");
                opened.push(scene);
            }
            let assigned: Vec<_> = [(1, "player"), (2, "member")].into_iter()
                .filter_map(|(bit, role)| (roles & bit != 0).then_some(role)).collect();
            let mut member = write("group.opensocial.membership", PLAYER, &membership(PLAYER, &assigned));
            member.action = OpAction::Update;
            let grants: Vec<_> = [("player", player_grants), ("member", member_grants)].into_iter()
                .map(|(role, mask)| {
                    let scopes: Vec<_> = [(1, SET_CAST), (2, CLOSE)].into_iter()
                        .filter(|(bit, _)| mask & bit != 0).map(|(_, method)| format!("rpc:{method}")).collect();
                    json!({"role":role,"assignable":[],"scopes":scopes})
                }).collect();
            let mut permissions = write("group.opensocial.permissions", "self", &json!({"grants":grants}));
            permissions.action = OpAction::Update;
            f.admin(vec![member, permissions]).await;
            let signed = f.token(PLAYER, WORLD, CONTROLS);
            let (status, controls) = f.controls(WORLD, &signed).await;
            if roles == 0 {
                assert_eq!(status, StatusCode::FORBIDDEN, "{controls}");
            } else {
                assert_eq!(status, StatusCode::OK, "{controls}");
                assert_eq!(controls["orderedTurns"], true, "host support does not depend on grants");
            }
            let granted = if roles & 1 != 0 { player_grants } else { 0 }
                | if roles & 2 != 0 { member_grants } else { 0 };
            for (index, (method, field, bit)) in [(SET_CAST, "setCast", 1), (CLOSE, "close", 2)].into_iter().enumerate() {
                let scene = &opened[index];
                let (status, body) = f.post(method, json!({
                    "op":format!("mutate-{index}"), "world":WORLD, "scene":scene["scene"],
                    "swapRecord":scene["cid"], "cast":[MEMBER],
                }), PLAYER).await;
                let allowed = granted & bit != 0;
                assert_eq!(status, if allowed { StatusCode::OK } else { StatusCode::FORBIDDEN }, "{body}");
                if roles != 0 {
                    assert_eq!(controls[field], allowed);
                }
            }
        });
    }
}

/// A discovery credential is reusable but cannot retain authority after role deletion.
/// Catches consuming query tokens, cached policy, and trusting discovery instead of checking a write.
#[tokio::test]
async fn scene_controls_are_read_only_and_lose_removed_roles_before_mutation() {
    let f = Fixture::new().await;
    let (status, opened) = f
        .post(OPEN, json!({"op":"target","world":WORLD,"title":"Target"}), GM)
        .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let signed = f.token(GM, &format!("{WORLD}#motet_tenor"), CONTROLS);
    let before = f.audit().await;
    for _ in 0..2 {
        let (status, controls) = f.controls(WORLD, &signed).await;
        assert_eq!(status, StatusCode::OK, "{controls}");
        assert_eq!(
            controls,
            json!({
                "setCast":true,"close":true,"orderedTurns":true,"characterCast":true,
                "exactPublicEdits":true,"sceneTools":true,"moveScene":true
            })
        );
    }
    let claims = signed.split('.').nth(1).expect("JWT claims");
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).expect("base64 claims")).unwrap();
    assert!(
        f.handle()
            .reader()
            .get(&keys::service_token(&Did::new(GM), claims["jti"].as_str().unwrap()))
            .await
            .unwrap()
            .is_none(),
        "read-only query must not spend a token"
    );
    assert_eq!(f.audit().await, before);
    let mut remove = write("group.opensocial.role", "gm", &json!({"displayName":"GM"}));
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    assert_eq!(f.controls(WORLD, &signed).await.0, StatusCode::FORBIDDEN);
    for method in [SET_CAST, CLOSE] {
        assert_eq!(
            f.post(
                method,
                json!({
                    "op":"removed-role", "world":WORLD, "scene":opened["scene"],
                    "swapRecord":opened["cid"], "cast":[MEMBER],
                }),
                GM
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
}

/// Discovery only exposes a verified member's own target World's controls.
/// Catches skipping exact lxm validation or using the query World independently of the audience.
#[tokio::test]
async fn scene_controls_refuse_nonmembers_wrong_methods_and_cross_world_tokens() {
    let f = Fixture::new().await;
    let owner = f.token(OWNER, WORLD, CONTROLS);
    for query in [
        format!("{WORLD}&world={WORLD}"),
        format!("{WORLD}&actor={OWNER}"),
        "not-a-did".into(),
    ] {
        assert_eq!(f.controls(&query, &owner).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        f.controls(WORLD, &f.token(STRANGER, WORLD, CONTROLS)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.controls(WORLD, &f.token(OWNER, WORLD, CLOSE)).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        f.controls(WORLD, &f.token(OWNER, "did:plc:another", CONTROLS)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        f.controls(
            WORLD,
            &f.token(OWNER, "did:web:elsewhere.example#motet_tenor", CONTROLS)
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}
