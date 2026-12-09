use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use chrono::Utc;
use motet_net::{Fetcher, Policy, identity::DidResolver};
use serde_json::json;
use tower::ServiceExt as _;

use super::*;

const APP: &str = "https://app.example.test";
const OWNER: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const SPACE: &str = "at:space/did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/at.motet.pilot.space.membersScene/3k5c5oqqa2222";

struct BrowserFixture {
    cookie: String,
    session: SessionRef,
    provider: String,
}

impl BrowserFixture {
    async fn new(server: &Server, provider: String) -> Self {
        let grant = Grant {
            did: OWNER.into(),
            handle: "person.example.test".into(),
            pds: provider.clone(),
            issuer: provider.clone(),
            token_endpoint: format!("{provider}/token"),
            revocation_endpoint: None,
            access_token: "original".into(),
            refresh_token: "original".into(),
            expires_at: Utc::now().timestamp() + 120,
            scope: "atproto".into(),
            dpop_private_key: vec![1; 32],
        };
        let cookie = server
            .store
            .create_session(&grant, Utc::now() + chrono::Duration::minutes(2))
            .await
            .expect("sealed grant");
        let session = SessionRef::from_cookie(&cookie).expect("session reference");
        Self {
            cookie,
            session,
            provider,
        }
    }

    async fn start_pending_post(&self, server: &Server) -> (Stamp, Request<Body>) {
        let stamp = Stamp::new(Purpose::Post, Phase::Selected);
        let deadline = Instant::now() + Duration::from_secs(30);
        let space: SpaceUri = SPACE.parse().expect("fixture Space");
        let choice = Choice {
            owner: OWNER.into(),
            provider: self.provider.clone(),
            target: Target::Selected {
                space: space.clone(),
                generation: None,
                open_attempt: None,
            },
        };
        assert!(
            server
                .store
                .begin_scene_slot(&self.session, stamp, &choice, deadline)
                .await
                .expect("original choice")
        );
        let selection = server
            .store
            .scene_slot(&self.session)
            .await
            .expect("read choice")
            .expect("current choice")
            .into_selection(self.session)
            .expect("typed selection");
        let intent = Intent::for_scene_selection(&selection, stamp.id, true).expect("post consent scope");
        let requested = server.wanted_scene_scope(&intent).expect("configured consent scope");
        let nonce = Uuid::new_v4();
        assert!(
            server
                .store
                .mark_scene_slot(&self.session, stamp, None, Phase::Authorizing, Some(nonce), 0)
                .await
                .expect("claimed callback slot")
        );
        let stamp = stamp.at(Phase::Authorizing);
        let state = format!("{PREFIX}{}", generate_state());
        let binding = generate_state();
        let provider = &self.provider;
        // Supply a validated-shape pending envelope; the provider trap distinguishes
        // a real attempt to exchange it from declining before any outbound request.
        let pending: PendingScene = serde_json::from_value(json!({
            "pending": {
                "expected_did": OWNER, "pds": provider, "issuer": provider,
                "authorization_endpoint": format!("{provider}/authorize"), "token_endpoint": format!("{provider}/token"),
                "pushed_authorization_request_endpoint": format!("{provider}/par"),
                "state": state, "pkce_verifier":"fixture-only", "dpop_private_key": vec![1_u8;32], "created_at": Utc::now().timestamp()
            },
            "consent": { "owner": self.session.as_bytes(), "generation": 0, "did": OWNER, "pds": provider, "issuer": provider,
                "attempt": stamp.id, "target": {"Scene": {"space": space, "write": true}}, "requested": requested },
            "stamp": stamp, "nonce": nonce
        })).expect("fixture pending envelope");
        server
            .store
            .store_scene_pending(
                &state,
                &self.session,
                &binding,
                &pending,
                Utc::now() + chrono::Duration::seconds(30),
            )
            .await
            .expect("seal callback");
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", &state)
            .append_pair("iss", provider)
            .append_pair("code", "fixture-code")
            .finish();
        let callback_cookie = login_cookie_name(&state).expect("callback cookie name");
        let request = Request::builder()
            .uri(format!("{CALLBACK}?{query}"))
            .header(
                header::COOKIE,
                format!(
                    "{}={}; {callback_cookie}={binding}",
                    super::super::SESSION_COOKIE,
                    self.cookie
                ),
            )
            .body(Body::empty())
            .expect("bound callback request");
        (stamp, request)
    }

    async fn assert_original_grant(&self, server: &Server) {
        let active = server
            .store
            .stable_session::<Grant>(&self.session)
            .await
            .expect("session lookup")
            .expect("original still live");
        assert_eq!(active.generation, 0);
        assert_eq!(active.grant.scope, "atproto");
    }
}

/// A Post callback can land on a read-only replica after legitimate
/// authorization starts elsewhere. It cannot reach the provider or install a
/// grant, and only its exact authorizing choice becomes retryable.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn post_callback_on_read_only_replica_refuses_before_exchange() {
    let (server, provider, attempts, provider_task) = setup().await;
    for (posting, expected_requests) in [(Posting::Unavailable, 0), (Posting::Mounted, 1)] {
        let browser = BrowserFixture::new(&server, provider.clone()).await;
        let (stamp, callback) = browser.start_pending_post(&server).await;
        let response = server
            .router_with_scene_posting(posting)
            .oneshot(callback)
            .await
            .expect("serve OAuth callback");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], "/play/continue?consent=retry");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(attempts.load(Ordering::Relaxed), expected_requests);
        let slot = server
            .store
            .scene_slot(&browser.session)
            .await
            .expect("choice lookup")
            .expect("exact claim remains");
        assert_eq!(slot.stamp, stamp.at(Phase::Retry));
        browser.assert_original_grant(&server).await;
    }
    provider_task.abort();
}

async fn setup() -> (Arc<Server>, String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("provider listener");
    let provider = format!("http://{}", listener.local_addr().expect("fixture issuer"));
    let attempts = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&attempts);
    let trap = Router::new().fallback(move || {
        let hits = Arc::clone(&hits);
        async move {
            hits.fetch_add(1, Ordering::Relaxed);
            StatusCode::BAD_REQUEST
        }
    });
    let provider_task = tokio::spawn(async move { axum::serve(listener, trap).await.expect("fixture provider") });
    let keys = tempfile::tempdir().expect("disposable keys");
    let signing = keys.path().join("signing");
    let session = keys.path().join("session");
    std::fs::write(&signing, [1; 32]).expect("fixture signing key");
    std::fs::write(&session, [2; 32]).expect("fixture session key");
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("fixture network");
    let resolver = Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.test"));
    let server = Server::new(
        pool,
        APP.into(),
        provider.clone(),
        &signing,
        &session,
        fetcher,
        resolver,
    )
    .expect("real AppView OAuth server")
    .with_private_consent(&provider, "did:web:tenor.example.test")
    .expect("fixture consent provider")
    .with_member_scene_continuation()
    .expect("controlled callback");
    (server, provider, attempts, provider_task)
}
