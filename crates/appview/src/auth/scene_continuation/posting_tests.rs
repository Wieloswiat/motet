use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use chrono::Utc;
use motet_net::{Fetcher, Policy, identity::DidResolver};
use motet_xrpc::server::{Authenticate, Service};
use serde_json::json;
use tower::ServiceExt as _;

use super::*;
use crate::api;
use crate::private_spaces::{continuation_wire, entry};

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

    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, APP.parse().unwrap());
        let cookie = format!("{}={}", super::super::SESSION_COOKIE, self.cookie);
        headers.insert(header::COOKIE, cookie.parse().unwrap());
        headers
    }

    fn choice(&self) -> Choice {
        Choice {
            owner: OWNER.into(),
            provider: self.provider.clone(),
            target: Target::Selected {
                space: SPACE.parse().expect("fixture Space"),
                generation: None,
                open_attempt: None,
            },
        }
    }

    async fn start_pending_post(&self, server: &Server, result: (&str, &str)) -> (Stamp, Request<Body>) {
        let stamp = Stamp::new(Purpose::Post, Phase::Selected);
        let deadline = Instant::now() + Duration::from_secs(30);
        let choice = self.choice();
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
        let (_, space, _) = selection.consent_target().expect("live scene choice");
        let intent = Intent::for_scene_selection(&selection, stamp.id, true).expect("post consent scope");
        let requested = server
            .wanted_scene_scope(&intent, "atproto")
            .expect("configured consent scope");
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
        // Exercise the real sealed pending envelope without asking a provider for a code.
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
            .append_pair(result.0, result.1)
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
/// authorization starts elsewhere. The exact authorizing choice becomes
/// retryable regardless of the reply; the original grant stays live.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn post_callback_on_read_only_replica_retries_without_installing_grant() {
    let fixture = setup().await;
    for (posting, provider_reply, phase, advisory) in [
        (
            Posting::Unavailable,
            ("code", "fixture-code"),
            Phase::Retry,
            "/play/continue?consent=retry",
        ),
        (
            Posting::Unavailable,
            ("error", "access_denied"),
            Phase::Retry,
            "/play/continue?consent=retry",
        ),
        (
            Posting::Mounted,
            ("error", "access_denied"),
            Phase::Denied,
            "/play/continue?consent=denied",
        ),
    ] {
        let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
        let (stamp, callback) = browser.start_pending_post(&fixture.primary, provider_reply).await;
        let response = fixture
            .replica
            .router_with_scene_posting(posting)
            .oneshot(callback)
            .await
            .expect("serve OAuth callback");
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], advisory);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(fixture.attempts.load(Ordering::Relaxed), 0);
        let slot = fixture
            .primary
            .store
            .scene_slot(&browser.session)
            .await
            .expect("choice lookup")
            .expect("exact claim remains");
        assert_eq!(slot.stamp, stamp.at(phase));
        browser.assert_original_grant(&fixture.primary).await;
    }
}

struct Fixture {
    primary: Arc<Server>,
    replica: Arc<Server>,
    provider: String,
    attempts: Arc<AtomicUsize>,
    provider_task: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.provider_task.abort();
    }
}

async fn setup() -> Fixture {
    setup_with_provider(Router::new()).await
}

async fn setup_with_provider(routes: Router<sqlx::PgPool>) -> Fixture {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("provider listener");
    let provider = format!("http://{}", listener.local_addr().expect("fixture issuer"));
    let attempts = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&attempts);
    let trap = routes.with_state(pool.clone()).fallback(move || {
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
    let resolver: Arc<dyn atproto_identity::traits::IdentityResolver> =
        Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.test"));
    let build = || {
        Server::new(
            pool.clone(),
            APP.into(),
            provider.clone(),
            &signing,
            &session,
            fetcher.clone(),
            Arc::clone(&resolver),
        )
        .expect("real AppView OAuth server")
        .with_private_consent(&provider, "did:web:tenor.example.test")
        .expect("fixture consent provider")
        .with_member_scene_continuation()
        .expect("controlled callback")
    };
    Fixture {
        primary: build(),
        replica: build(),
        provider,
        attempts,
        provider_task,
    }
}

/// A stale tab can show another tab's request but retain its own attempt ID.
/// Neither a mismatch nor an expired slot may dispatch the old opening.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn recovering_an_opening_needs_both_the_original_attempt_and_the_displayed_request() {
    let fixture = setup().await;
    let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
    let headers = browser.headers();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let start = |attempt| fixture.primary.claim_scene_open(&headers, attempt, None);
    let cancelled = start(first).await.unwrap().stamp;
    fixture
        .primary
        .cancel_scene_continuation(&headers, cancelled)
        .await
        .unwrap();
    let active = start(second).await.unwrap().stamp;
    let recover = |attempt, id| fixture.replica.claim_scene_open(&headers, attempt, Some(id));
    for (attempt, id) in [(first, active.id), (second, cancelled.id), (first, cancelled.id)] {
        assert!(matches!(recover(attempt, id).await, Err(ContinuationError::Gone)));
    }
    assert_eq!(recover(second, active.id).await.unwrap().stamp, active);
    sqlx::query("UPDATE service.members_scene_continuations SET expires_at = clock_timestamp() WHERE id = $1")
        .bind(active.id)
        .execute(&fixture.primary.pool)
        .await
        .unwrap();
    assert!(matches!(recover(first, active.id).await, Err(ContinuationError::Gone)));
    assert!(matches!(recover(second, active.id).await, Err(ContinuationError::Gone)));
    assert!(
        fixture
            .primary
            .scene_continuation_status(&headers)
            .await
            .unwrap()
            .is_none()
    );
    assert_ne!(start(Uuid::new_v4()).await.unwrap().stamp.id, active.id);
}

/// An older Post approval needs no portrait permission, even on another
/// replica. Reusing the ready flag instead of checking the live scope would
/// still permit posting after the player switches to a read-only grant.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn legacy_scene_consent_remains_usable_only_for_the_actions_still_granted() {
    let fixture = setup().await;
    let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
    let headers = browser.headers();
    let store = &fixture.primary.store;
    let mut current = store.stable_session::<Grant>(&browser.session).await.unwrap().unwrap();
    let space: SpaceUri = SPACE.parse().unwrap();
    let legacy = login::SCOPE.replace("blob:image/jpeg ", "");
    let read = format!("{legacy} {}", crate::auth::pds::exact_space_read_scope(&space));
    current.grant.scope = format!("{read} {}", crate::auth::pds::exact_space_post_scope(&space));
    assert!(
        store
            .install_consent(&browser.session, 0, &current.grant)
            .await
            .unwrap()
    );
    let selected = Stamp::new(Purpose::Post, Phase::Selected);
    let deadline = Instant::now() + Duration::from_secs(30);
    assert!(
        store
            .begin_scene_slot(&browser.session, selected, &browser.choice(), deadline)
            .await
            .unwrap()
    );
    let started = fixture
        .replica
        .consent_scene_choice(&headers, selected, Posting::Mounted)
        .await
        .unwrap();
    assert!(started.authorize_url.is_none());
    let resolve = |usage| fixture.primary.resolve_scene_continuation(&headers, selected.id, usage);
    assert!(resolve(SceneUse::Post).await.is_ok());
    current.grant.scope = read;
    assert!(
        store
            .install_consent(&browser.session, 1, &current.grant)
            .await
            .unwrap()
    );
    assert!(resolve(SceneUse::Read).await.is_ok());
    assert!(matches!(
        resolve(SceneUse::Post).await,
        Err(ContinuationError::ConsentRequired)
    ));
    assert_eq!(fixture.attempts.load(Ordering::Relaxed), 0);
}

/// A scene choice can outlast an access token while the player writes. Refusing
/// expiry before refreshing strands the draft; trusting the old approval after
/// refreshing ignores a narrower scope or a choice lost during the call.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_long_writing_session_requires_the_same_choice_and_refreshed_post_permission() {
    use crate::auth::pds::{exact_space_post_scope, exact_space_read_scope};

    #[derive(Clone, Copy)]
    enum Refresh {
        Same,
        ReadOnly,
        Cancelled,
    }

    let space: SpaceUri = SPACE.parse().unwrap();
    let read = format!("{} {}", login::SCOPE, exact_space_read_scope(&space));
    let post = format!("{read} {}", exact_space_post_scope(&space));
    for outcome in [Refresh::Same, Refresh::ReadOnly, Refresh::Cancelled] {
        let scope = match outcome {
            Refresh::ReadOnly => &read,
            Refresh::Same | Refresh::Cancelled => &post,
        };
        let reply = json!({
            "access_token":"renewed", "refresh_token":"rotated", "token_type":"DPoP",
            "expires_in":600, "scope":scope, "sub":OWNER
        });
        let stamp = Stamp::new(Purpose::Post, Phase::Ready);
        let refresh = move |State(pool): State<sqlx::PgPool>| async move {
            if matches!(outcome, Refresh::Cancelled) {
                sqlx::query("DELETE FROM service.members_scene_continuations WHERE id = $1")
                    .bind(stamp.id)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            ([("dpop-nonce", "fixture")], axum::Json(reply))
        };
        let fixture = setup_with_provider(Router::new().route("/token", axum::routing::post(refresh))).await;
        let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
        let headers = browser.headers();
        let store = &fixture.primary.store;
        let mut current = store.stable_session::<Grant>(&browser.session).await.unwrap().unwrap();
        current.grant.scope.clone_from(&post);
        current.grant.expires_at = Utc::now().timestamp() - 1;
        assert!(
            store
                .install_consent(&browser.session, current.generation, &current.grant)
                .await
                .unwrap()
        );
        let deadline = Instant::now() + Duration::from_secs(60);
        assert!(
            store
                .begin_scene_slot(&browser.session, stamp, &browser.choice(), deadline)
                .await
                .unwrap()
        );

        let server = &fixture.replica;
        let begin = |id| server.begin_scene_use(&headers, id, SceneUse::Post);
        let recheck = |usage| server.resolve_scene_continuation(&headers, stamp.id, usage);
        assert_eq!(server.scene_continuation_status(&headers).await.unwrap(), Some(stamp));
        assert!(matches!(begin(Uuid::new_v4()).await, Err(ContinuationError::Gone)));
        assert!(matches!(
            recheck(SceneUse::Post).await,
            Err(ContinuationError::ConsentRequired)
        ));

        let result = begin(stamp.id).await;
        match outcome {
            Refresh::Same => {
                assert_eq!(result.unwrap().consent_target(), Some((browser.session, &space, None)));
                assert!(recheck(SceneUse::Post).await.is_ok());
            }
            Refresh::ReadOnly => {
                assert!(matches!(result, Err(ContinuationError::ConsentRequired)));
                assert!(recheck(SceneUse::Read).await.is_ok());
            }
            Refresh::Cancelled => assert!(matches!(result, Err(ContinuationError::Gone))),
        }
    }
}

/// Canceling in another tab must discard already-staged prose, even if a
/// fresh choice opens the same scene under the same live read consent.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn returning_to_the_same_scene_cannot_release_an_earlier_tabs_page() {
    use crate::private_spaces::read_wire::release;

    let fixture = setup().await;
    let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
    let headers = browser.headers();
    let store = &fixture.primary.store;
    let mut current = store.stable_session::<Grant>(&browser.session).await.unwrap().unwrap();
    let space: SpaceUri = SPACE.parse().unwrap();
    current.grant.scope = format!("{} {}", login::SCOPE, crate::auth::pds::exact_space_read_scope(&space));
    assert!(
        store
            .install_consent(&browser.session, 0, &current.grant)
            .await
            .unwrap()
    );

    let choice = browser.choice();
    let deadline = Instant::now() + Duration::from_secs(30);
    let begin = |stamp| store.begin_scene_slot(&browser.session, stamp, &choice, deadline);
    let first = Stamp::new(Purpose::Read, Phase::Ready);
    assert!(begin(first).await.unwrap());
    let page = |stamp: Stamp| release(&fixture.primary, &headers, stamp.id, b"private page");
    assert!(page(first).await.is_ok());
    fixture
        .replica
        .cancel_scene_continuation(&headers, first)
        .await
        .unwrap();
    let second = Stamp::new(Purpose::Read, Phase::Ready);
    assert!(begin(second).await.unwrap());
    assert!(page(first).await.is_err());
    assert!(page(second).await.is_ok());
}

/// A read-only replica must neither request Post consent nor revoke a grant
/// merely because another process is still refreshing it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn read_only_status_and_post_refusals_do_not_change_live_session_or_choice() {
    let fixture = setup().await;
    let browser = BrowserFixture::new(&fixture.primary, fixture.provider.clone()).await;
    let router = read_only_continuation(&fixture.replica);
    let choice = browser.choice();
    let store = &fixture.primary.store;
    let read = Stamp::new(Purpose::Read, Phase::Ready);
    let deadline = Instant::now() + Duration::from_secs(30);
    assert!(
        store
            .begin_scene_slot(&browser.session, read, &choice, deadline)
            .await
            .expect("ready Read selection")
    );
    assert_read_only_rpc(&router, &browser, Some(("preparePost", read))).await;
    assert_eq!(
        store
            .scene_slot(&browser.session)
            .await
            .expect("read choice")
            .expect("unchanged ready choice")
            .stamp,
        read
    );
    let post = Stamp::new(Purpose::Post, Phase::Selected);
    assert!(
        store
            .replace_scene_slot(&browser.session, read, post, &choice, deadline)
            .await
            .expect("fixture later Post selection")
    );
    assert_read_only_rpc(&router, &browser, Some(("consent", post))).await;
    assert_eq!(
        store
            .scene_slot(&browser.session)
            .await
            .expect("post choice")
            .expect("unchanged selected choice")
            .stamp,
        post
    );
    browser.assert_original_grant(&fixture.primary).await;
    assert_eq!(fixture.attempts.load(Ordering::Relaxed), 0);

    let pool = &fixture.primary.pool;
    sqlx::query("UPDATE service.oauth_sessions SET refreshing = TRUE WHERE id = $1")
        .bind(browser.session.as_bytes())
        .execute(pool)
        .await
        .expect("refresh marker from other replica");
    assert_read_only_rpc(&router, &browser, None).await;
    let flags: (bool, bool, i64) =
        sqlx::query_as("SELECT refreshing, revoked, generation FROM service.oauth_sessions WHERE id = $1")
            .bind(browser.session.as_bytes())
            .fetch_one(pool)
            .await
            .expect("original refresh marker");
    assert_eq!(flags, (true, false, 0));
    assert_eq!(fixture.attempts.load(Ordering::Relaxed), 0);
}

fn read_only_continuation(auth: &Arc<Server>) -> Router {
    let service_auth: Authenticate =
        Arc::new(|_| panic!("a private play method cannot fall back to bearer authentication"));
    let fetcher = Fetcher::new(Policy::default()).expect("unused roster client network");
    let resolver = Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.test"));
    let client = crate::writes::client::Client::new(
        fetcher,
        resolver,
        "https://tenor.example.test",
        "did:web:tenor.example.test",
    )
    .expect("unused roster client");
    let state = Arc::new(api::State {
        pool: auth.pool.clone(),
        auth: Arc::clone(auth),
        client: Arc::new(client),
    });
    continuation_wire::register(Service::new(auth.authenticate(service_auth)), Posting::Unavailable)
        .into_router(state)
        .expect("isolated read-only registry")
        .layer(axum::middleware::from_fn(entry::no_store))
}

async fn assert_read_only_rpc(router: &Router, browser: &BrowserFixture, choice: Option<(&str, Stamp)>) {
    let (method, nsid, body, status, code) = if let Some((action, stamp)) = choice {
        (
            Method::POST,
            "memberSceneContinuation",
            Body::from(
                json!({"action":action,"id":stamp.id,"purpose":stamp.purpose,"status":stamp.status}).to_string(),
            ),
            StatusCode::NOT_IMPLEMENTED,
            "NotSupported",
        )
    } else {
        (
            Method::GET,
            "getMemberSceneContinuation",
            Body::empty(),
            StatusCode::UNAUTHORIZED,
            "AuthRequired",
        )
    };
    let request = Request::builder()
        .method(method)
        .uri(format!("/xrpc/at.motet.pilot.{nsid}"))
        .header(header::ORIGIN, APP)
        .header(
            header::COOKIE,
            format!("{}={}", super::super::SESSION_COOKIE, browser.cookie),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("same-cookie XRPC request");
    let response = router.clone().oneshot(request).await.expect("live XRPC service");
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    let body = to_bytes(response.into_body(), 4096).await.expect("bounded error");
    let json: serde_json::Value = serde_json::from_slice(&body).expect("protocol error");
    assert_eq!(json["error"], code);
}
