use atproto_record::tid::Tid;
use atproto_space::credential::create_space_credential;
use atproto_space::http_signature::sign_credential_use;
use axum::http::HeaderMap;
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_worldmoderation::NSID as MODERATE;
use motet_lexicons::at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE;
use motet_lexicons::at_motet_pilot_tenor_checkmembersscenereader::NSID;
use motet_tenor::scenes::{MembersChanged, OPEN_MEMBERS};
use motet_tenor::spaces::SpaceInfo;
use tower::ServiceExt as _;

use super::{
    ALICE, BOB, Body, Bytes, Did, Fixture, KeyData, KeyType, OTHER_WORLD, PutRow, RemoveAlice, Request, SpaceUri,
    StatusCode, Value, WORLD, generate_key, header, json, keys, now, spaces, to_bytes, to_public,
};

const APP: &str = "https://motet.example.test/oauth/client-metadata.json";
const OTHER_APP: &str = "https://other.example.test/oauth/client-metadata.json";

async fn try_open(f: &Fixture, op: &str, cast: &[&str]) -> (StatusCode, Bytes) {
    let jti = Tid::new().to_string();
    let token = f.token(BOB, WORLD, OPEN_MEMBERS, Some(&jti), now() + 60);
    let request = Request::post(format!("/xrpc/{OPEN_MEMBERS}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"op":op,"world":WORLD,"title":"Fixture scene","cast":cast}).to_string(),
        ))
        .expect("valid fixture request");
    let response = f
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("tenor routes the open request");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4096)
        .await
        .expect("bounded open receipt");
    (status, bytes)
}

async fn open_scene(f: &Fixture, op: &str) -> MembersChanged {
    let (status, bytes) = try_open(f, op, &[]).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        std::str::from_utf8(&bytes).unwrap_or("non-UTF-8 response")
    );
    serde_json::from_slice(&bytes).expect("valid tenor response JSON")
}

/// Both DIDs hold the same member role. Trusting that role alone would let
/// another World join the cast even though it cannot act as a reader.
#[tokio::test]
async fn only_personal_readers_can_join_a_private_cast() {
    let f = Fixture::configured(true, true).await;
    assert_eq!(try_open(&f, "scene", &[OTHER_WORLD]).await.0, StatusCode::CONFLICT);
    assert_eq!(try_open(&f, "scene", &[ALICE]).await.0, StatusCode::OK);
}

async fn space_info(f: &Fixture, space: &SpaceUri) -> SpaceInfo {
    spaces::info(f.shard.reader(), space)
        .await
        .expect("scene inventory exists")
}

async fn store_info(f: &Fixture, info: &SpaceInfo) {
    let row = PutRow(
        keys::space_info(&info.space),
        serde_json::to_vec(info).expect("inventory encodes").into(),
    );
    f.shard
        .run(row)
        .await
        .expect("shard running")
        .expect("fixture row commits");
}

struct Credential {
    token: String,
    holder: KeyData,
}

impl Credential {
    // Seed the durable output of an approved mint, but use real World and holder signatures.
    // These router tests exercise verification/recheck, not fetching the app's metadata at mint time.
    async fn issued(f: &Fixture, info: &SpaceInfo, member: Option<&str>, app: Option<&str>) -> Self {
        let holder = generate_key(KeyType::P256Private).expect("holder has a P-256 key");
        let public = to_public(&holder).expect("holder public key");
        let signing_key = f.keys.get(WORLD).expect("World signing key");
        let minted = create_space_credential(WORLD, &info.space, &public.to_string(), app, signing_key, 120)
            .expect("World signs a credential");
        let key = keys::space_credential(&info.space.to_string(), &Did::new(WORLD), &minted.claims.jti);
        let row: Bytes = serde_json::to_vec(&json!({
            "space":info.space,"generation":info.generation,"member":member,"claims":minted.claims,"revoked":false,
        }))
        .expect("issued credential ledger encodes")
        .into();
        f.shard
            .run(PutRow(key, row))
            .await
            .expect("shard running")
            .expect("seed issuance ledger");
        Self {
            token: minted.token,
            holder,
        }
    }

    fn headers(&self) -> HeaderMap {
        self.headers_for(&self.holder)
    }

    fn headers_for(&self, signing: &KeyData) -> HeaderMap {
        let signed = sign_credential_use(&self.token, WORLD, signing).expect("holder signs the request");
        let mut headers = HeaderMap::new();
        for (name, value) in signed.iter() {
            headers.insert(
                header::HeaderName::from_static(name),
                value.parse().expect("signature is a valid header"),
            );
        }
        headers
    }

    async fn sponsor_still_works(&self, f: &Fixture, space: &SpaceUri) {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("space", &space.to_string())
            .append_pair("limit", "1")
            .finish();
        let mut request = Request::get(format!("/xrpc/com.atproto.space.listWriters?{query}"))
            .body(Body::empty())
            .expect("valid fixture request");
        *request.headers_mut() = self.headers();
        assert_eq!(
            f.router
                .clone()
                .oneshot(request)
                .await
                .expect("tenor routes writer listing")
                .status(),
            StatusCode::OK
        );
    }
}

async fn verdict(f: &Fixture, method: &str, body: Value, mut headers: HeaderMap) -> (StatusCode, Value) {
    let mut request = Request::post(format!("/xrpc/{method}"))
        .body(Body::from(body.to_string()))
        .expect("valid fixture request");
    headers.insert(
        header::CONTENT_TYPE,
        "application/json".parse().expect("valid Content-Type"),
    );
    *request.headers_mut() = headers;
    let result = f
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("tenor routes the verdict");
    assert_eq!(result.headers()[header::CACHE_CONTROL], "private, no-store");
    let status = result.status();
    let bytes = to_bytes(result.into_body(), 4096).await.expect("bounded verdict JSON");
    (
        status,
        serde_json::from_slice(&bytes).expect("valid tenor response JSON"),
    )
}

fn target(space: &SpaceUri, reader: &str) -> Value {
    json!({"space":space.to_string(),"reader":reader})
}

/// The write opt-in must not install a new reader protocol on the same host.
#[tokio::test]
async fn scene_reader_is_absent_from_the_default_router_even_with_private_writes_enabled() {
    let f = Fixture::configured(true, false).await;
    let scene = open_scene(&f, "default-off").await;
    let info = space_info(&f, &scene.space).await;
    let credential = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    assert_eq!(
        verdict(&f, NSID, target(&scene.space, ALICE), credential.headers())
            .await
            .0,
        StatusCode::NOT_IMPLEMENTED
    );
}

/// Only an exact signed holder and its explicitly authorized current member can see the incarnation.
#[tokio::test]
async fn reader_verdict_is_bound_to_the_holder_member_app_and_scene() {
    let f = Fixture::configured(true, true).await;
    let scene = open_scene(&f, "first").await;
    let neighbor = open_scene(&f, "neighbor").await;
    let info = space_info(&f, &scene.space).await;
    let alice = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    let bob = Credential::issued(&f, &info, Some(BOB), Some(APP)).await;
    let no_app = Credential::issued(&f, &info, Some(ALICE), None).await;
    let request = target(&scene.space, ALICE);
    let applied = f.shard.reader().get(keys::APPLIED).await.expect("read applied marker");
    let no_auth = verdict(&f, NSID, request.clone(), HeaderMap::new()).await;
    assert_eq!(no_auth.0, StatusCode::UNAUTHORIZED);
    let mut service = HeaderMap::new();
    service.insert(
        header::AUTHORIZATION,
        format!("Bearer {}", f.token(ALICE, WORLD, NSID, None, now() + 60))
            .parse()
            .expect("valid service token header"),
    );
    assert_eq!(
        verdict(&f, NSID, request.clone(), service).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        verdict(&f, NSID, request.clone(), alice.headers_for(&bob.holder))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let miss = verdict(&f, NSID, request.clone(), bob.headers()).await;
    assert_eq!(miss.0, StatusCode::NOT_FOUND);
    assert_eq!(verdict(&f, NSID, request.clone(), no_app.headers()).await, miss);
    assert_eq!(
        verdict(&f, NSID, target(&neighbor.space, ALICE), alice.headers()).await,
        miss
    );
    let different_world: SpaceUri = format!("at:space/{OTHER_WORLD}/{MEMBERS_SCENE}/{}", scene.scene)
        .parse()
        .expect("valid fixture Space URI");
    assert_eq!(
        verdict(&f, NSID, target(&different_world, ALICE), alice.headers()).await,
        miss
    );
    let encoded_method = "at.motet.pilot.tenor.checkMembersScene%52eader";
    assert_eq!(
        verdict(&f, encoded_method, request, alice.headers()).await,
        (StatusCode::OK, json!({"generation":scene.generation,"suspended":false}))
    );
    assert_eq!(
        f.shard.reader().get(keys::APPLIED).await.expect("read applied marker"),
        applied
    );
}

async fn owner_request(f: &Fixture, method: &str, body: Value) -> Value {
    let jti = Tid::new().to_string();
    let token = f.token(BOB, WORLD, method, Some(&jti), now() + 60);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("valid service token header"),
    );
    let (status, reply) = verdict(f, method, body, headers).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

/// A held reader credential must follow a suspension and its reversal without
/// losing read access or reporting another member's suspension.
#[tokio::test]
async fn suspension_follows_the_reader_not_the_credential_or_scene() {
    let f = Fixture::configured(true, true).await;
    let scene = open_scene(&f, "before-suspension").await;
    let info = space_info(&f, &scene.space).await;
    let alice = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    let bob = Credential::issued(&f, &info, Some(BOB), Some(APP)).await;
    let request = target(&scene.space, ALICE);
    let live = verdict(&f, NSID, request.clone(), alice.headers()).await;
    let mut roster = owner_request(
        &f,
        MODERATE,
        json!({"world":WORLD,"membersOnly":true,"action":"status"}),
    )
    .await;
    for (action, suspended) in [("suspend", true), ("reinstate", false)] {
        let member = roster["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["member"] == ALICE)
            .unwrap();
        let edit = json!({"world":WORLD,"membersOnly":true,"action":action,"op":action,
            "member":ALICE,"revision":member["revision"]});
        roster = owner_request(&f, MODERATE, edit).await;
        assert_eq!(
            verdict(&f, NSID, request.clone(), alice.headers()).await,
            (
                StatusCode::OK,
                json!({"generation":scene.generation,"suspended":suspended})
            )
        );
        assert_eq!(verdict(&f, NSID, target(&scene.space, BOB), bob.headers()).await, live);
        assert_eq!(
            verdict(&f, NSID, request.clone(), bob.headers()).await.0,
            StatusCode::NOT_FOUND
        );
    }
}

/// A cached verdict could miss the archive. A mismatched credential must not
/// reveal the transition even while its holder remains a member.
#[tokio::test]
async fn archive_changes_only_the_write_hint_for_the_authorized_reader() {
    let f = Fixture::configured(true, true).await;
    let scene = open_scene(&f, "before-archive").await;
    let info = space_info(&f, &scene.space).await;
    let alice = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    let bob = Credential::issued(&f, &info, Some(BOB), Some(APP)).await;
    let request = target(&scene.space, ALICE);
    let live = verdict(&f, NSID, request.clone(), alice.headers()).await;
    assert_eq!(
        live,
        (StatusCode::OK, json!({"generation":scene.generation,"suspended":false}))
    );
    let miss = verdict(&f, NSID, request.clone(), bob.headers()).await;
    assert_eq!(miss.0, StatusCode::NOT_FOUND);

    let settings = owner_request(&f, MANAGE, json!({"world":WORLD,"action":"get"})).await;
    let archive = json!({"world":WORLD,"action":"archive","op":"pause","revision":settings["revision"]});
    let archived = owner_request(&f, MANAGE, archive).await;
    assert_eq!(verdict(&f, NSID, request.clone(), bob.headers()).await, miss);
    assert_eq!(
        verdict(&f, NSID, request.clone(), alice.headers()).await,
        (
            StatusCode::OK,
            json!({"generation":scene.generation,"archived":true,"suspended":false})
        )
    );
    alice.sponsor_still_works(&f, &scene.space).await;

    let reopen = json!({"world":WORLD,"action":"reopen","op":"resume","revision":archived["revision"]});
    owner_request(&f, MANAGE, reopen).await;
    assert_eq!(verdict(&f, NSID, request, alice.headers()).await, live);
}

/// A credential cannot preserve an old generation, app decision, or Alice's removed grant while Bob still syncs.
#[tokio::test]
async fn held_credentials_follow_generation_app_changes_and_member_removal() {
    let f = Fixture::configured(true, true).await;
    let scene = open_scene(&f, "replacement").await;
    let mut info = space_info(&f, &scene.space).await;
    let alice_old = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    info.generation = Tid::new().to_string();
    info.allowed_clients = Some(vec![APP.into()]);
    store_info(&f, &info).await;
    let alice = Credential::issued(&f, &info, Some(ALICE), Some(APP)).await;
    let other_app = Credential::issued(&f, &info, Some(ALICE), Some(OTHER_APP)).await;
    let bob = Credential::issued(&f, &info, Some(BOB), Some(APP)).await;
    let applied = f.shard.reader().get(keys::APPLIED).await.expect("read applied marker");
    let request = target(&scene.space, ALICE);
    assert_eq!(
        verdict(&f, NSID, request.clone(), alice.headers()).await,
        (StatusCode::OK, json!({"generation":info.generation,"suspended":false}))
    );
    assert!(
        !verdict(&f, NSID, request.clone(), alice_old.headers())
            .await
            .0
            .is_success()
    );
    let spoof = json!({"space":scene.space.to_string(),"reader":ALICE,"clientId":APP});
    assert_eq!(
        verdict(&f, NSID, spoof.clone(), alice.headers()).await.0,
        StatusCode::BAD_REQUEST
    );
    assert!(!verdict(&f, NSID, spoof, other_app.headers()).await.0.is_success());
    assert!(
        !verdict(&f, NSID, request.clone(), other_app.headers())
            .await
            .0
            .is_success()
    );
    assert_eq!(
        f.shard.reader().get(keys::APPLIED).await.expect("read applied marker"),
        applied
    );
    f.shard
        .run(RemoveAlice)
        .await
        .expect("shard running")
        .expect("Alice is removed");
    let after_removal = f.shard.reader().get(keys::APPLIED).await.expect("read applied marker");
    assert!(!verdict(&f, NSID, request, alice.headers()).await.0.is_success());
    bob.sponsor_still_works(&f, &scene.space).await;
    assert_eq!(
        verdict(&f, NSID, target(&scene.space, BOB), bob.headers()).await,
        (StatusCode::OK, json!({"generation":info.generation,"suspended":false}))
    );
    assert_eq!(
        f.shard.reader().get(keys::APPLIED).await.expect("read applied marker"),
        after_removal
    );
}
