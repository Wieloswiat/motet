//! The authenticated AppView client targets only the author's exact Space record.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use atproto_dasl::compute_cid_from_json;
use atproto_identity::key::{KeyData, KeyType};
use atproto_oauth::workflow::OAuthClient;
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{Duration, Utc};
use motet_appview::MIGRATOR;
use motet_appview::auth::pds::{Grant, PdsClient, PdsError, PrivatePostAttempt};
use motet_appview::auth::store::{SessionRef, SessionStore};
use motet_net::{Fetcher, Policy};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const AUTHOR: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const KIND: &str = "at.motet.pilot.space.membersScene";
const SCENE: &str = "3k5c5oqqa2222";
const OTHER_SCENE: &str = "3k5c5oqqa2223";
const COLLECTION: &str = "at.motet.pilot.post";

fn space(key: &str) -> SpaceUri {
    format!("at:space/{WORLD}/{KIND}/{key}").parse().expect("fixture Space")
}

fn record(body: &str) -> Value {
    json!({"$type":COLLECTION,"world":WORLD,"scene":SCENE,"body":body,
           "register":"out-of-character","createdAt":"2026-12-08T00:00:00Z"})
}

#[derive(Default)]
struct PlayerPds {
    entries: BTreeMap<String, Value>,
    write_requests: usize,
    read_requests: usize,
    unexpected_requests: usize,
    lose_next_response: bool,
    read_override: Option<(StatusCode, Value)>,
}

type PdsState = Arc<Mutex<PlayerPds>>;

fn target(space: &str, repo: &str, collection: &str, rkey: &str) -> String {
    assert_eq!(repo, AUTHOR, "the authenticated session supplies the repo");
    assert_eq!(collection, COLLECTION);
    assert!(SpaceUri::parse(space).is_ok());
    assert!(Tid::decode(rkey).is_ok());
    format!("{space}/{repo}/{collection}/{rkey}")
}

fn cid(value: &Value) -> String {
    compute_cid_from_json(value)
        .expect("fixture record is encodable")
        .to_string()
}

async fn unexpected(State(state): State<PdsState>) -> StatusCode {
    state.lock().expect("fixture lock").unexpected_requests += 1;
    StatusCode::NOT_IMPLEMENTED
}

async fn create(State(state): State<PdsState>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> Response {
    assert_eq!(
        headers.get(header::AUTHORIZATION).expect("DPoP authorization"),
        "DPoP fake-token"
    );
    assert!(headers.contains_key("dpop"));
    let field = |key| body.get(key).and_then(Value::as_str).expect("fixture create field");
    let uri = target(field("space"), field("repo"), field("collection"), field("rkey"));
    assert_eq!(body.get("validate"), Some(&Value::Bool(true)));
    let mut state = state.lock().expect("fixture lock");
    state.write_requests += 1;
    if state.entries.contains_key(&uri) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"RecordAlreadyExists"}))).into_response();
    }
    let value = body.get("record").expect("fixture post").clone();
    let pin = cid(&value);
    state.entries.insert(uri.clone(), value);
    let lose_response = std::mem::take(&mut state.lose_next_response);
    drop(state);
    if lose_response {
        // The record is durable, but the client never receives a successful body.
        let closed =
            futures::stream::once(async { Err::<Bytes, _>(std::io::Error::other("connection lost after write")) });
        return Body::from_stream(closed).into_response();
    }
    Json(json!({"uri":uri,"cid":pin})).into_response()
}

async fn read(
    State(state): State<PdsState>,
    Query(query): Query<HashMap<String, String>>,
    request: Request,
) -> Response {
    assert_eq!(
        request
            .headers()
            .get(header::AUTHORIZATION)
            .expect("DPoP authorization"),
        "DPoP fake-token"
    );
    assert!(request.headers().contains_key("dpop"));
    let field = |key| query.get(key).map(String::as_str).expect("fixture read field");
    let uri = target(field("space"), field("repo"), field("collection"), field("rkey"));
    let mut state = state.lock().expect("fixture lock");
    state.read_requests += 1;
    if let Some((status, body)) = state.read_override.as_ref() {
        return (*status, Json(body.clone())).into_response();
    }
    state.entries.get(&uri).map_or_else(
        || (StatusCode::NOT_FOUND, Json(json!({"error":"RecordNotFound"}))).into_response(),
        |value| Json(json!({"uri": uri, "cid": cid(value), "value": value})).into_response(),
    )
}

struct Fixture {
    state: PdsState,
    client: PdsClient,
    session: SessionRef,
    server: JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new(scope: String) -> Self {
        let state = PdsState::default();
        let router = axum::Router::new()
            .route("/xrpc/com.atproto.space.createRecord", post(create))
            .route("/xrpc/com.atproto.space.getRecord", get(read))
            .fallback(unexpected)
            .layer(axum::middleware::from_fn(
                |request: Request, next: axum::middleware::Next| async move {
                    let mut response = next.run(request).await;
                    response
                        .headers_mut()
                        .insert("DPoP-Nonce", header::HeaderValue::from_static("fixture-nonce"));
                    response
                },
            ))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fixture PDS");
        let base = format!("http://{}", listener.local_addr().expect("bound URL"));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.expect("serve fixture PDS") });
        let pool = motet_testkit::services::database().await;
        MIGRATOR.run(&pool).await.expect("fixture service migrations");
        let store = SessionStore::new(pool, [12; 32]);
        let grant = Grant {
            did: AUTHOR.into(),
            handle: "author.example.test".into(),
            pds: base.clone(),
            issuer: base,
            token_endpoint: "https://unused.example.test/token".into(),
            revocation_endpoint: None,
            access_token: "fake-token".into(),
            refresh_token: "unused".into(),
            expires_at: (Utc::now() + Duration::hours(1)).timestamp(),
            scope,
            dpop_private_key: vec![1; 32],
        };
        let cookie = store
            .create_session(&grant, Utc::now() + Duration::hours(1))
            .await
            .expect("seal fixture grant");
        let session = SessionRef::from_cookie(&cookie).expect("fixture session reference");
        let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback test fetcher");
        let client = PdsClient::new(
            fetcher,
            store,
            OAuthClient {
                client_id: "https://app.example.test/metadata".into(),
                redirect_uri: "https://app.example.test/callback".into(),
                private_signing_key_data: KeyData::new(KeyType::P256Private, vec![2; 32]),
            },
        );
        Self {
            state,
            client,
            session,
            server,
        }
    }

    async fn publish(
        &self,
        space: &SpaceUri,
        key: &str,
        value: &Value,
        attempt: PrivatePostAttempt,
    ) -> Result<motet_rules::StrongRef, PdsError> {
        self.client
            .publish_private_post_by_ref(&self.session, space, key, value, attempt)
            .await
    }
}

fn grant() -> String {
    format!(
        "atproto space:{KIND}?authority={WORLD}&action=create&collection={COLLECTION} space:{KIND}?authority={WORLD}&action=read_self"
    )
}

/// The same author TID survives a lost response and resume without another write.
/// A collision with a different value and a matching key in a second Space must not alias.
#[tokio::test]
#[ignore = "integration: PostgreSQL and loopback PDS boundary"]
async fn lost_response_and_resume_reconcile_the_same_private_record_without_overwriting() {
    let f = Fixture::new(grant()).await;
    let key = Tid::new().to_string();
    let original = record("original private draft");
    let scene = space(SCENE);
    f.state.lock().unwrap().lose_next_response = true;
    let pinned = f
        .publish(&scene, &key, &original, PrivatePostAttempt::First)
        .await
        .unwrap();
    assert_eq!(pinned.uri.as_str(), format!("{scene}/{AUTHOR}/{COLLECTION}/{key}"));
    assert_eq!(pinned.cid.as_str(), cid(&original));
    assert_eq!(
        f.publish(&scene, &key, &original, PrivatePostAttempt::Resume)
            .await
            .unwrap(),
        pinned
    );
    assert!(matches!(
        f.publish(&scene, &key, &record("different content"), PrivatePostAttempt::First)
            .await,
        Err(PdsError::PrivatePostConflict)
    ));
    let mut other_record = original.clone();
    other_record["scene"] = OTHER_SCENE.into();
    let other = f
        .publish(&space(OTHER_SCENE), &key, &other_record, PrivatePostAttempt::Resume)
        .await
        .unwrap();
    assert_ne!(other.uri, pinned.uri);
    assert_eq!(other.cid.as_str(), cid(&other_record));
    let pds = f.state.lock().unwrap();
    assert_eq!(pds.entries.get(pinned.uri.as_str()), Some(&original));
    assert_eq!(pds.write_requests, 3);
    assert_eq!(pds.read_requests, 4);
    assert_eq!(
        pds.unexpected_requests, 0,
        "private operations must never fall back to a public repo"
    );
}

/// Only an exact record-absence verdict permits creating on resume; a wrong URI,
/// corrupt declared CID, forbidden read or service outage must not authorize it.
#[tokio::test]
#[ignore = "integration: PostgreSQL and loopback PDS boundary"]
async fn rejects_unverified_readback_without_creating_on_ambiguous_misses() {
    let f = Fixture::new(grant()).await;
    let key = Tid::new().to_string();
    let scene = space(SCENE);
    let original = record("fixture content");
    let uri = format!("{scene}/{AUTHOR}/{COLLECTION}/{key}");
    for returned in [
        json!({"uri":format!("{}/{AUTHOR}/{COLLECTION}/{key}",space(OTHER_SCENE)), "cid":cid(&original), "value":original}),
        json!({"uri":uri, "cid":cid(&record("other content")), "value":original}),
    ] {
        f.state.lock().unwrap().read_override = Some((StatusCode::OK, returned));
        assert!(matches!(
            f.publish(&scene, &key, &original, PrivatePostAttempt::Resume).await,
            Err(PdsError::Response)
        ));
    }
    for (status, error) in [
        (StatusCode::NOT_FOUND, "RepoNotFound"),
        (StatusCode::FORBIDDEN, "InsufficientScope"),
        (StatusCode::SERVICE_UNAVAILABLE, "Unavailable"),
    ] {
        f.state.lock().unwrap().read_override = Some((status, json!({"error":error})));
        assert!(
            matches!(f.publish(&scene, &key, &original, PrivatePostAttempt::Resume).await, Err(PdsError::Status(observed)) if observed==status)
        );
    }
    let pds = f.state.lock().unwrap();
    assert_eq!(pds.write_requests, 0);
    assert_eq!(pds.unexpected_requests, 0);
}

/// Creating without own-repo read consent could strand an uncertain write;
/// ordinary repo write scopes must not enable private writes at all.
#[tokio::test]
#[ignore = "integration: PostgreSQL and loopback PDS boundary"]
async fn refuses_missing_space_consent_before_sending_private_bytes() {
    for scope in [
        format!("atproto repo:{COLLECTION}?action=create"),
        format!("atproto space:{KIND}?authority={WORLD}&action=create&collection={COLLECTION}"),
    ] {
        let f = Fixture::new(scope).await;
        assert!(matches!(
            f.publish(
                &space(SCENE),
                &Tid::new().to_string(),
                &record("do not send"),
                PrivatePostAttempt::First
            )
            .await,
            Err(PdsError::PrivatePostConsent)
        ));
        let pds = f.state.lock().unwrap();
        assert_eq!(
            (pds.write_requests, pds.read_requests, pds.unexpected_requests),
            (0, 0, 0)
        );
    }
}

/// Private prose must not be sent to a different scene or any other modality.
#[tokio::test]
#[ignore = "integration: PostgreSQL and loopback PDS boundary"]
async fn refuses_a_different_scene_world_or_space_modality_before_write() {
    let f = Fixture::new(grant()).await;
    let key = Tid::new().to_string();
    let value = record("must stay in the selected members scene");
    for wrong in [
        space(OTHER_SCENE),
        format!("at:space/{WORLD}/group.opensocial.members/{SCENE}")
            .parse()
            .unwrap(),
        format!("at:space/{AUTHOR}/{KIND}/{SCENE}").parse().unwrap(),
    ] {
        assert!(matches!(
            f.publish(&wrong, &key, &value, PrivatePostAttempt::First).await,
            Err(PdsError::InvalidRequest)
        ));
    }
    let pds = f.state.lock().unwrap();
    assert_eq!(
        (pds.write_requests, pds.read_requests, pds.unexpected_requests),
        (0, 0, 0)
    );
}
