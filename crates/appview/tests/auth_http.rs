//! Browser session boundaries use real XRPC dispatch and PostgreSQL state.

mod support;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::model::{Document, VerificationMethod};
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use chrono::{Duration, Utc};
use motet_appview::MIGRATOR;
use motet_appview::api;
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::{SessionRef, SessionStore};
use motet_net::identity::DidResolver;
use motet_net::{Fetcher, Policy};
use motet_xrpc::service_auth;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt as _;
use url::Url;

const ORIGIN: &str = support::ORIGIN;
const APPVIEW_DID: &str = "did:web:motet.example";
const ALICE: &str = "did:plc:aliceaccount222222222222";
const BOB: &str = "did:plc:bobaccount22222222222222";
const SESSION_COOKIE: &str = "__Host-motet_session";
const LOGIN_COOKIE: &str = "__Host-motet_login_current";

async fn setup() -> (SessionStore, axum::Router) {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let oauth = support::oauth(pool.clone());
    let fetcher = Fetcher::new(Policy::default()).expect("fetcher");
    let resolver = Arc::new(DidResolver::new(fetcher, "https://plc.directory"));
    let service_auth = service_auth::authenticate(resolver, Arc::new(|_| true));
    let api = api::served_router(
        Arc::new(api::State {
            pool,
            auth: Arc::clone(&oauth),
            client: support::client(),
        }),
        oauth.authenticate(service_auth),
        motet_xrpc::limits::Limits::new(1, 1, std::time::Duration::from_secs(60), None),
        None,
        "/unused".into(),
        None,
        Arc::new(motet_appview::moderation::Moderators::new("").expect("no report reviewers")),
    )
    .expect("served AppView router");
    (store, api)
}

fn grant() -> Grant {
    Grant {
        did: "did:plc:alice".into(),
        handle: "alice.example".into(),
        pds: "https://pds.example".into(),
        issuer: "https://pds.example".into(),
        token_endpoint: "https://pds.example/oauth/token".into(),
        revocation_endpoint: None,
        access_token: "private-access-token".into(),
        refresh_token: "private-refresh-token".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope: "atproto".into(),
        dpop_private_key: vec![3; 32],
    }
}

fn request(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().uri(uri);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    request.body(Body::empty()).expect("request")
}

fn query(path: &str, values: &[(&str, &str)]) -> String {
    let mut url = Url::parse(&format!("{ORIGIN}{path}")).expect("URL");
    url.query_pairs_mut().extend_pairs(values.iter().copied());
    format!("{}?{}", url.path(), url.query().expect("query"))
}

fn form_request(path: &str, origin: Option<&str>, fields: &[(&str, &str)]) -> Request<Body> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish();
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(origin) = origin {
        request = request.header(header::ORIGIN, origin);
    }
    request.body(Body::from(body)).expect("form request")
}

/// An attacker must not start a login in a victim's browser or complete one
/// without the same-origin POST; otherwise login CSRF can replace its account.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cross_origin_login_starts_and_unbound_callbacks_are_refused() {
    let (_store, router) = setup().await;
    for path in ["/oauth/sign-in", "/oauth/sign-up"] {
        for origin in [
            None,
            Some("https://attacker.example"),
            Some("https://sibling.motet.example"),
        ] {
            let response = router
                .clone()
                .oneshot(form_request(path, origin, &[("identifier", "attacker.example")]))
                .await
                .expect("start response");
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(response.headers().get(header::SET_COOKIE).is_none());
        }
        let response = router.clone().oneshot(request(path, None)).await.expect("GET response");
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
    let state = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let callback = query(
        "/oauth/callback",
        &[
            ("state", state),
            ("code", "attacker-code"),
            ("iss", "https://attacker.example"),
        ],
    );
    let cookie = format!("{LOGIN_COOKIE}=attacker-binding");
    let response = router
        .oneshot(request(&callback, Some(&cookie)))
        .await
        .expect("callback response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

/// An attacker must not turn the post-login redirect into a foreign origin,
/// including with authority syntax or encoded path separators.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn login_rejects_foreign_or_ambiguous_return_paths_before_contacting_pds() {
    let (_store, router) = setup().await;
    for path in [
        "https://attacker.example/",
        "//attacker.example/",
        "/\\attacker.example/",
        "/%2fattacker.example/",
        "/%5cattacker.example/",
        "/%252fattacker.example/",
        "/%25%32%46attacker.example/",
        "/.//attacker.example/",
        "/%0d%0aLocation: https://attacker.example/",
    ] {
        let request = form_request("/oauth/sign-up", Some(ORIGIN), &[("returnTo", path)]);
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        assert!(response.headers().get(header::LOCATION).is_none());
    }
}

/// The published confidential-client key must verify the configured signer
/// without disclosing its private scalar, or the PDS cannot authenticate it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn metadata_publishes_the_matching_public_key_without_the_private_scalar() {
    use atproto_identity::key::{KeyData, KeyType};
    use atproto_oauth::jwk::{WrappedJsonWebKey, to_key_data};
    use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint, verify};

    let (_store, router) = setup().await;
    let response = router
        .clone()
        .oneshot(request("/oauth/client-metadata.json", None))
        .await
        .expect("metadata");
    assert_eq!(response.status(), StatusCode::OK);
    let metadata: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await.expect("body")).expect("metadata JSON");
    assert_eq!(metadata["client_id"], format!("{ORIGIN}/oauth/client-metadata.json"));
    assert_eq!(metadata["token_endpoint_auth_method"], "private_key_jwt");
    assert_eq!(metadata["jwks_uri"], format!("{ORIGIN}/oauth/jwks.json"));

    let response = router.oneshot(request("/oauth/jwks.json", None)).await.expect("JWKS");
    assert_eq!(response.status(), StatusCode::OK);
    let jwks: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await.expect("body")).expect("JWKS JSON");
    let keys = jwks["keys"].as_array().expect("JWKS keys");
    assert_eq!(keys.len(), 1);
    let key = keys.first().expect("one key");
    assert!(
        key.get("d").is_none(),
        "a public JWKS must not contain the private scalar"
    );
    let public = to_key_data(&serde_json::from_value::<WrappedJsonWebKey>(key.clone()).expect("public JWK"))
        .expect("public key");
    let private = KeyData::new(KeyType::P256Private, vec![1; 32]);
    let header: Header = private.clone().try_into().expect("JWT header");
    let now = u64::try_from(Utc::now().timestamp()).expect("current time after epoch");
    let claims = Claims::new(JoseClaims {
        issuer: Some(format!("{ORIGIN}/oauth/client-metadata.json")),
        issued_at: Some(now),
        expiration: Some(now + 60),
        ..Default::default()
    });
    let assertion = mint(&private, &header, &claims).expect("client assertion");
    assert!(
        verify(&assertion, &public).is_ok(),
        "the advertised key must verify the signer"
    );
}

fn pending_login(state: &str, previous: Option<&SessionRef>) -> Value {
    json!({
        "pending": {
            "expected_did": "did:plc:alice",
            "handle": "alice.example",
            "pds": "https://pds.example",
            "issuer": "https://issuer.example",
            "authorization_endpoint": "https://issuer.example/oauth/authorize",
            "token_endpoint": "https://issuer.example/oauth/token",
            "pushed_authorization_request_endpoint": "https://issuer.example/oauth/par",
            "revocation_endpoint": null,
            "state": state,
            "pkce_verifier": "private-verifier",
            "dpop_private_key": [3, 4, 5],
            "created_at": Utc::now().timestamp()
        },
        "browser": {
            "previous": previous.map(SessionRef::as_bytes),
            "signed_in": previous.is_some(),
            "add": previous.is_some()
        },
        "return_to": "/worlds"
    })
}

/// A stale signed-out page cannot silently replace a live account if a
/// different tab has signed in since the page loaded.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn starting_another_login_requires_the_displayed_account() {
    let (store, router) = setup().await;
    let current = store
        .create_session(&grant(), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    for mut start in [
        form_request("/oauth/sign-up", Some(ORIGIN), &[]),
        form_request("/oauth/sign-in", Some(ORIGIN), &[("identifier", "alice.example")]),
    ] {
        start
            .headers_mut()
            .insert(header::COOKIE, format!("{SESSION_COOKIE}={current}").parse().unwrap());
        let response = router.clone().oneshot(start).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
    assert!(store.get_session::<Grant>(&current).await.unwrap().is_some());
}

/// Only the latest ordinary login can complete. The old callback must
/// neither consume the newer attempt nor expire its cookie.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_discarded_callback_preserves_the_newer_login() {
    let (store, router) = setup().await;
    let old = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let new = "bcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR";
    let binding = "unpredictable-browser-binding-for-test";
    let cookie = format!("{LOGIN_COOKIE}={binding}");
    for state in [old, new] {
        store
            .store_pending(
                state,
                binding,
                &pending_login(state, None),
                Utc::now() + Duration::minutes(10),
            )
            .await
            .unwrap();
    }
    for (state, expected) in [
        (old, StatusCode::BAD_REQUEST),
        (new, StatusCode::SEE_OTHER),
        (new, StatusCode::BAD_REQUEST),
    ] {
        let denied = query(
            "/oauth/callback",
            &[
                ("state", state),
                ("error", "access_denied"),
                ("iss", "https://issuer.example"),
            ],
        );
        let response = router.clone().oneshot(request(&denied, Some(&cookie))).await.unwrap();
        assert_eq!(response.status(), expected);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
}

/// A fresh session can arrive while a different tab is finishing the
/// sign-in start request. Logging out must also cancel that tab's attempt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn signing_out_cancels_an_ordinary_login_started_without_a_session() {
    let (store, router) = setup().await;
    let current = store
        .create_session(&grant(), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    let state = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let binding = "unpredictable-browser-binding-for-test";
    store
        .store_pending(
            state,
            binding,
            &pending_login(state, None),
            Utc::now() + Duration::minutes(10),
        )
        .await
        .unwrap();
    let logout = Request::post("/oauth/sign-out-all")
        .header(header::ORIGIN, ORIGIN)
        .header(
            header::COOKIE,
            format!("{LOGIN_COOKIE}={binding}; {SESSION_COOKIE}={current}"),
        )
        .header("X-Motet-Account", "did:plc:alice")
        .body(Body::empty())
        .unwrap();
    let response = router.oneshot(logout).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(store.consume_pending::<Value>(state, binding).await.unwrap().is_none());
}

/// Denying a second login returns to sign-in without replacing or clearing
/// the first session; provider error strings cannot choose the redirect.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn provider_denial_keeps_the_original_account() {
    let (store, router) = setup().await;
    let current = store
        .create_session(&grant(), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    let reference = SessionRef::from_cookie(&current).unwrap();
    let state = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let binding = "unpredictable-browser-binding-for-test";
    let pending = pending_login(state, Some(&reference));
    let cookie = format!("{LOGIN_COOKIE}={binding}; {SESSION_COOKIE}={current}");
    for (error, expected) in [("access_denied", "cancelled"), ("other&redirect=/", "failed")] {
        store
            .store_pending(state, binding, &pending, Utc::now() + Duration::minutes(10))
            .await
            .unwrap();
        let denied = query(
            "/oauth/callback",
            &[("state", state), ("error", error), ("iss", "https://issuer.example")],
        );
        let response = router.clone().oneshot(request(&denied, Some(&cookie))).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers()[header::LOCATION],
            format!("/sign-in?add=true&error={expected}")
        );
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert!(store.get_session::<Grant>(&current).await.unwrap().is_some());
    }
}

/// A code from another OAuth server or a different flow cannot complete the
/// browser-bound login; otherwise an issuer mix-up could sign in an attacker.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn callback_refuses_mismatched_state_and_issuer_and_consumes_the_attempt() {
    let (store, router) = setup().await;
    let state = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    let other_state = "bcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQR";
    let binding = "unpredictable-browser-binding-for-test";
    let pending = pending_login(state, None);
    store
        .store_pending(state, binding, &pending, Utc::now() + Duration::minutes(10))
        .await
        .expect("pending login");
    let cookie = format!("{LOGIN_COOKIE}={binding}");
    let wrong_state = query(
        "/oauth/callback",
        &[
            ("state", other_state),
            ("code", "code"),
            ("iss", "https://issuer.example"),
        ],
    );
    let response = router
        .clone()
        .oneshot(request(&wrong_state, Some(&cookie)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let wrong_issuer = query(
        "/oauth/callback",
        &[("state", state), ("code", "code"), ("iss", "https://attacker.example")],
    );
    let response = router
        .clone()
        .oneshot(request(&wrong_issuer, Some(&cookie)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let replay = query(
        "/oauth/callback",
        &[("state", state), ("code", "code"), ("iss", "https://issuer.example")],
    );
    let response = router.oneshot(request(&replay, Some(&cookie))).await.expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

/// A cookie must cease authorizing XRPC calls at expiry or logout, even if a
/// browser continues to send its former value.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn expired_and_signed_out_sessions_cannot_use_session_methods() {
    let (store, router) = setup().await;
    let expired = store
        .create_session(&grant(), Utc::now() - Duration::seconds(1))
        .await
        .expect("expired session");
    let expired = format!("{SESSION_COOKIE}={expired}");
    let endpoint = "/xrpc/at.motet.pilot.auth.getSession";
    let response = router
        .clone()
        .oneshot(request(endpoint, Some(&expired)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let live = store
        .create_session(&grant(), Utc::now() + Duration::hours(1))
        .await
        .expect("live session");
    let cookie = format!("{SESSION_COOKIE}={live}");
    let response = router
        .clone()
        .oneshot(request(endpoint, Some(&cookie)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.expect("body")).expect("session JSON");
    assert_eq!(
        body,
        json!({"did": "did:plc:alice", "handle": "alice.example", "canManageWorlds":false})
    );

    let cross_origin = Request::builder()
        .method("POST")
        .uri("/oauth/sign-out")
        .header(header::ORIGIN, "https://attacker.example")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(cross_origin).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let sign_out = Request::builder()
        .method("POST")
        .uri("/oauth/sign-out")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(sign_out).await.expect("response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cleared = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("cleared cookie")
        .to_str()
        .expect("header");
    assert!(cleared.contains("Max-Age=0") && cleared.contains("HttpOnly") && cleared.contains("Secure"));
    let response = router
        .oneshot(request(endpoint, Some(&cookie)))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// A legacy World `DPoP` token is not an AppView cookie session, even when a
/// caller presents it directly to a session-only method.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn legacy_dpop_credentials_do_not_authenticate_as_browser_sessions() {
    let (_store, router) = setup().await;
    let request = Request::builder()
        .uri("/xrpc/at.motet.pilot.auth.getSession")
        .header(header::AUTHORIZATION, "DPoP world-session-token")
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// Same-site sibling origins cannot use a browser's cookie to submit an
/// unsafe XRPC procedure; otherwise a cross-origin page could write as it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cookie_authenticated_procedures_require_the_exact_appview_origin() {
    use axum::response::IntoResponse as _;
    use motet_xrpc::server::{Authenticate, Service};
    use motet_xrpc::{Access, Caller, Kind, Method};

    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let oauth = support::oauth(pool);
    let cookie = store
        .create_session(&grant(), Utc::now() + Duration::hours(1))
        .await
        .expect("session");
    let anonymous: Authenticate = Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) }));
    let router = Service::new(oauth.authenticate(anonymous))
        .method(
            Method {
                nsid: "test.browser.write",
                kind: Kind::Procedure,
                access: Access::AppviewSession,
                max_body: 0,
            },
            |(), _caller, _input| async { Ok(StatusCode::NO_CONTENT.into_response()) },
        )
        .into_router(())
        .expect("router");
    let cookie = format!("{SESSION_COOKIE}={cookie}");
    for (origin, expected) in [
        ("https://sibling.motet.example", StatusCode::UNAUTHORIZED),
        (ORIGIN, StatusCode::NO_CONTENT),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri("/xrpc/test.browser.write")
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), expected);
    }
}

struct CountingDirectory {
    documents: BTreeMap<String, Document>,
    resolutions: AtomicUsize,
}

#[async_trait::async_trait]
impl IdentityResolver for CountingDirectory {
    async fn resolve(&self, subject: &str) -> anyhow::Result<Document> {
        self.resolutions.fetch_add(1, Ordering::SeqCst);
        self.documents
            .get(subject)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown DID {subject}"))
    }
}

struct ServiceAuthFixture {
    alice: KeyData,
    bob: KeyData,
    directory: Arc<CountingDirectory>,
}

impl ServiceAuthFixture {
    fn new() -> Self {
        let alice = generate_key(KeyType::K256Private).expect("Alice signing key");
        let bob = generate_key(KeyType::K256Private).expect("Bob signing key");
        let documents = BTreeMap::from([
            (ALICE.to_owned(), did_document(ALICE, &alice)),
            (BOB.to_owned(), did_document(BOB, &bob)),
        ]);
        Self {
            alice,
            bob,
            directory: Arc::new(CountingDirectory {
                documents,
                resolutions: AtomicUsize::new(0),
            }),
        }
    }

    fn router(&self, pool: PgPool) -> axum::Router {
        let files = tempfile::tempdir().expect("temporary key directory");
        let signing = files.path().join("signing");
        let sealing = files.path().join("sealing");
        std::fs::write(&signing, [1; 32]).expect("signing key");
        std::fs::write(&sealing, [2; 32]).expect("sealing key");
        let fetcher = Fetcher::new(Policy::default()).expect("fetcher");
        let resolver: Arc<dyn IdentityResolver> = Arc::<CountingDirectory>::clone(&self.directory);
        let oauth = motet_appview::auth::Server::new(
            pool.clone(),
            ORIGIN.into(),
            "https://pds.example".into(),
            &signing,
            &sealing,
            fetcher,
            Arc::clone(&resolver),
        )
        .expect("OAuth server");
        let service_auth = service_auth::authenticate(resolver, Arc::new(|aud| aud == APPVIEW_DID));
        api::router(
            Arc::new(api::State {
                pool,
                auth: Arc::clone(&oauth),
                client: support::client(),
            }),
            oauth.authenticate(service_auth),
        )
        .expect("AppView router")
    }
}

fn mint_token(key: &KeyData, issuer: &str, audience: &str, lxm: &str, jti: Option<&str>) -> String {
    let now = u64::try_from(Utc::now().timestamp()).expect("current time after epoch");
    let mut claims = Claims::new(JoseClaims {
        issuer: Some(issuer.to_owned()),
        audience: Some(audience.to_owned()),
        issued_at: Some(now),
        expiration: Some(now + 55),
        json_web_token_id: jti.map(str::to_owned),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), lxm.into());
    let header = Header::try_from(key.clone()).expect("JWT header");
    mint(key, &header, &claims).expect("signed service-auth JWT")
}

fn did_document(did: &str, key: &KeyData) -> Document {
    let public = to_public(key).expect("public key");
    let multibase = public.to_string();
    let multibase = multibase.strip_prefix("did:key:").unwrap_or(&multibase).to_owned();
    Document {
        context: Vec::new(),
        id: did.to_owned(),
        also_known_as: vec!["at://unverified-claim.example".into()],
        service: Vec::new(),
        verification_method: vec![VerificationMethod::Multikey {
            id: format!("{did}#atproto"),
            controller: did.to_owned(),
            public_key_multibase: multibase,
            extra: HashMap::default(),
        }],
        extra: HashMap::default(),
    }
}

fn lazy_pool() -> PgPool {
    PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .expect("lazy pool")
}

/// Combining a Cookie header with an Authorization header must fail closed
/// before DID resolution, session storage or body reads, so a caller can never
/// smuggle a bearer token alongside a browser cookie or confuse CORS caching.
#[tokio::test]
async fn combined_cookie_and_authorization_headers_fail_closed_before_verification() {
    let fixture = ServiceAuthFixture::new();
    let router = fixture.router(lazy_pool());
    let valid_session_token = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.auth.getSession",
        Some("jti-1"),
    );
    let valid_write_token = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.createPost",
        Some("jti-2"),
    );

    for (method, uri, cookie, token) in [
        (
            "GET",
            "/xrpc/at.motet.pilot.auth.getSession",
            "__Host-motet_session=anything",
            valid_session_token.as_str(),
        ),
        (
            "GET",
            "/xrpc/at.motet.pilot.auth.getSession",
            "other_cookie=1",
            valid_session_token.as_str(),
        ),
        (
            "POST",
            "/xrpc/at.motet.pilot.createPost",
            "__Host-motet_session=anything",
            valid_write_token.as_str(),
        ),
        (
            "GET",
            "/xrpc/at.motet.pilot.getWorld?actor=alice.example",
            "other_cookie=1",
            valid_session_token.as_str(),
        ),
    ] {
        let polls = Arc::new(AtomicUsize::new(0));
        let body_polls = Arc::clone(&polls);
        let body = Body::from_stream(futures::stream::poll_fn(move |_| {
            body_polls.fetch_add(1, Ordering::SeqCst);
            std::task::Poll::Ready(Some(Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"{}"))))
        }));
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, cookie)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(body)
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{method} {uri}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!response.headers().contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
        assert!(
            !response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
        );
        assert_eq!(polls.load(Ordering::SeqCst), 0);
        let payload: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.expect("body")).expect("error JSON");
        assert_eq!(payload["error"], "InvalidRequest");
    }
    assert_eq!(fixture.directory.resolutions.load(Ordering::SeqCst), 0);
}

/// Service-auth callers on AppView methods must match the configured AppView
/// DID, the exact NSID, a bare account issuer, and a non-empty bounded `jti`
/// on every write or control method before touching storage.
#[tokio::test]
async fn appview_router_enforces_audience_method_bare_issuer_jti_and_cookie_csrf_before_storage() {
    let fixture = ServiceAuthFixture::new();
    let router = fixture.router(lazy_pool());

    for (issuer, audience, lxm) in [
        (ALICE, "did:web:other.example", "at.motet.pilot.auth.getSession"),
        (ALICE, APPVIEW_DID, "at.motet.pilot.getPostStatus"),
        (
            &format!("{ALICE}#atproto_pds"),
            APPVIEW_DID,
            "at.motet.pilot.auth.getSession",
        ),
    ] {
        let token = mint_token(&fixture.alice, issuer, audience, lxm, Some("jti-session"));
        let request = Request::get("/xrpc/at.motet.pilot.auth.getSession")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{issuer} {audience} {lxm}");
    }

    let oversize_jti = "x".repeat(257);
    for (verb, uri, nsid) in [
        ("POST", "/xrpc/at.motet.pilot.beginWorld", "at.motet.pilot.beginWorld"),
        ("POST", "/xrpc/at.motet.pilot.finishWorld", "at.motet.pilot.finishWorld"),
        ("POST", "/xrpc/at.motet.pilot.openScene", "at.motet.pilot.openScene"),
        (
            "POST",
            "/xrpc/at.motet.pilot.setSceneCast",
            "at.motet.pilot.setSceneCast",
        ),
        ("POST", "/xrpc/at.motet.pilot.closeScene", "at.motet.pilot.closeScene"),
        (
            "GET",
            "/xrpc/at.motet.pilot.getSceneControls?world=did:plc:world0000000000000000000",
            "at.motet.pilot.getSceneControls",
        ),
        ("POST", "/xrpc/at.motet.pilot.createPost", "at.motet.pilot.createPost"),
    ] {
        for bad_jti in [None, Some(""), Some(oversize_jti.as_str())] {
            let token = mint_token(&fixture.alice, ALICE, APPVIEW_DID, nsid, bad_jti);
            let body = if verb == "GET" { Body::empty() } else { Body::from("{}") };
            let request = Request::builder()
                .method(verb)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(body)
                .expect("request");
            let response = router.clone().oneshot(request).await.expect("response");
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{nsid} {bad_jti:?}");
            assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
            assert!(
                !response
                    .headers()
                    .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            );
        }
    }

    // Cookie-authenticated procedures still require Origin == public_origin before reading sessions.
    for origin in [None, Some("https://attacker.example")] {
        let mut builder = Request::post("/xrpc/at.motet.pilot.createPost")
            .header(header::COOKIE, "__Host-motet_session=syntactically-valid-or-not");
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        let response = router
            .clone()
            .oneshot(builder.body(Body::from("{}")).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!response.headers().contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    }
}

/// Verified third-party service-auth callers can read `getSession` without
/// allowing unverified DID `alsoKnownAs` claims to spoof handles.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn service_auth_supports_session_reads_without_spoofing_unverified_handles() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let fixture = ServiceAuthFixture::new();
    let router = fixture.router(pool);

    let mut alice_grant = grant();
    alice_grant.did = ALICE.into();
    store
        .create_session(&alice_grant, Utc::now() + Duration::hours(1))
        .await
        .expect("Alice OAuth session");

    let bob_session_token = mint_token(
        &fixture.bob,
        BOB,
        APPVIEW_DID,
        "at.motet.pilot.auth.getSession",
        Some("bob-session-1"),
    );
    let response = router
        .clone()
        .oneshot(
            Request::get("/xrpc/at.motet.pilot.auth.getSession")
                .header(header::AUTHORIZATION, format!("Bearer {bob_session_token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
    );
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.expect("body")).expect("JSON");
    assert_eq!(body, json!({"did": BOB, "handle": "handle.invalid"}));

    let alice_session_token = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.auth.getSession",
        Some("alice-session-1"),
    );
    let response = router
        .oneshot(
            Request::get("/xrpc/at.motet.pilot.auth.getSession")
                .header(header::AUTHORIZATION, format!("Bearer {alice_session_token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.expect("body")).expect("JSON");
    assert_eq!(body, json!({"did": ALICE, "handle": "alice.example"}));
}

/// Service-auth `getPostStatus` returns the author's own post admission state
/// while concealing that post from any other authenticated caller.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn service_auth_supports_author_isolated_post_status_reads() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let fixture = ServiceAuthFixture::new();
    let router = fixture.router(pool.clone());

    let mut alice_grant = grant();
    alice_grant.did = ALICE.into();
    let alice_cookie = store
        .create_session(&alice_grant, Utc::now() + Duration::hours(1))
        .await
        .expect("Alice OAuth session");
    let alice_ref = SessionRef::from_cookie(&alice_cookie).expect("Alice session ref");

    let post_uri = format!("at://{ALICE}/at.motet.pilot.post/3k2post000001");
    let post_cid = "bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454";
    sqlx::query(
        "INSERT INTO service.outbox (id, account, op_id, kind, payload, state, session_id) \
         VALUES ($1, $2, '3k2post000001', 'create-post', $3, 'queued', $4)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(ALICE)
    .bind(json!({"stage": "admission", "world": "did:plc:world0000000000000000000", "uri": post_uri, "cid": post_cid}))
    .bind(alice_ref.as_bytes())
    .execute(&pool)
    .await
    .expect("seed outbox post");

    let status_uri = query("/xrpc/at.motet.pilot.getPostStatus", &[("uri", &post_uri)]);
    let alice_status_token = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.getPostStatus",
        Some("alice-status-1"),
    );
    let response = router
        .clone()
        .oneshot(
            Request::get(&status_uri)
                .header(header::AUTHORIZATION, format!("Bearer {alice_status_token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.expect("body")).expect("JSON");
    assert_eq!(body, json!({"uri": post_uri, "cid": post_cid, "status": "pending"}));

    let bob_status_token = mint_token(
        &fixture.bob,
        BOB,
        APPVIEW_DID,
        "at.motet.pilot.getPostStatus",
        Some("bob-status-1"),
    );
    let response = router
        .oneshot(
            Request::get(&status_uri)
                .header(header::AUTHORIZATION, format!("Bearer {bob_status_token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

async fn bearer_call(
    router: &axum::Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<&'static str>,
) -> (StatusCode, Value) {
    let payload = body.map_or_else(Body::empty, Body::from);
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(payload)
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4096).await.expect("body");
    (status, serde_json::from_slice(&bytes).expect("JSON"))
}

/// Service-auth PDS/tenor delegation enforces single-use `jti` replay
/// protection in PostgreSQL and requires an active unrevoked AppView OAuth grant.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn service_auth_writes_enforce_single_use_jti_and_active_oauth_session() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let fixture = ServiceAuthFixture::new();
    let router = fixture.router(pool);

    let mut alice_grant = grant();
    alice_grant.did = ALICE.into();
    let alice_cookie = store
        .create_session(&alice_grant, Utc::now() + Duration::hours(1))
        .await
        .expect("Alice OAuth session");

    let begin_uri = "/xrpc/at.motet.pilot.beginWorld";
    let bob_write_token = mint_token(
        &fixture.bob,
        BOB,
        APPVIEW_DID,
        "at.motet.pilot.beginWorld",
        Some("bob-write-once"),
    );
    let (status, body) = bearer_call(&router, "POST", begin_uri, &bob_write_token, Some("{}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "OAuthSessionRequired");
    let (replay_status, _) = bearer_call(&router, "POST", begin_uri, &bob_write_token, Some("{}")).await;
    assert_eq!(replay_status, StatusCode::UNAUTHORIZED);

    let alice_write_token = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.beginWorld",
        Some("alice-write-1"),
    );
    let (status, _) = bearer_call(&router, "POST", begin_uri, &alice_write_token, Some("{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (replay_status, _) = bearer_call(&router, "POST", begin_uri, &alice_write_token, Some("{}")).await;
    assert_eq!(replay_status, StatusCode::UNAUTHORIZED);

    let bob_controls_token = mint_token(
        &fixture.bob,
        BOB,
        APPVIEW_DID,
        "at.motet.pilot.getSceneControls",
        Some("bob-controls-once"),
    );
    let controls_uri = "/xrpc/at.motet.pilot.getSceneControls?world=did:plc:world0000000000000000000";
    let (status, body) = bearer_call(&router, "GET", controls_uri, &bob_controls_token, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "OAuthSessionRequired");
    let (replay_status, _) = bearer_call(&router, "GET", controls_uri, &bob_controls_token, None).await;
    assert_eq!(replay_status, StatusCode::UNAUTHORIZED);

    store.revoke(&alice_cookie).await.expect("revoke Alice session");
    let after_revoke = mint_token(
        &fixture.alice,
        ALICE,
        APPVIEW_DID,
        "at.motet.pilot.beginWorld",
        Some("alice-write-2"),
    );
    let (status, body) = bearer_call(&router, "POST", begin_uri, &after_revoke, Some("{}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "OAuthSessionRequired");
}
