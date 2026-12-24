use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Method, Request};
use motet_net::{Fetcher, Policy, identity::DidResolver};
use motet_xrpc::Caller;
use motet_xrpc::server::AuthenticationContext;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;
use crate::auth::{generate_state, session_cookie};

const APP: &str = "https://app.example.test";
const ALICE: &str = "did:web:alice.example";
const BOB: &str = "did:web:bob.example";

async fn setup() -> Arc<Server> {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signing = keys.path().join("signing");
    let session = keys.path().join("session");
    std::fs::write(&signing, [1; 32]).unwrap();
    std::fs::write(&session, [2; 32]).unwrap();
    let fetcher = Fetcher::new(Policy::default()).unwrap();
    let resolver = Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.test"));
    Server::new(
        pool,
        APP.into(),
        "https://pds.example".into(),
        &signing,
        &session,
        fetcher,
        resolver,
    )
    .unwrap()
}

fn grant(did: &str) -> Grant {
    Grant {
        did: did.into(),
        handle: did.trim_start_matches("did:web:").into(),
        pds: "https://pds.example".into(),
        issuer: "https://pds.example".into(),
        token_endpoint: "https://pds.example/token".into(),
        revocation_endpoint: None,
        access_token: "only the server may see this".into(),
        refresh_token: "private".into(),
        expires_at: Utc::now().timestamp() + 120,
        scope: "atproto".into(),
        dpop_private_key: vec![1; 32],
    }
}

fn headers(cookie: &str, did: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, HeaderValue::from_static(APP));
    headers.insert(header::COOKIE, format!("{SESSION_COOKIE}={cookie}").parse().unwrap());
    headers.insert(ACCOUNT, did.parse().unwrap());
    headers
}

fn bound(mut headers: HeaderMap) -> HeaderMap {
    headers.append(
        header::COOKIE,
        format!("{LOGIN_COOKIE}=existing-browser-binding").parse().unwrap(),
    );
    headers
}

// Pause after the callback claims its state, before the provider returns a grant.
async fn exchange(server: &Server, (pending, slot): (Login, store::LoginSlot)) -> (String, Login) {
    let state = generate_state();
    assert!(slot.activate(&server.store, &state, &pending).await.unwrap());
    let claimed = server
        .store
        .consume_pending(&state, &slot.binding)
        .await
        .unwrap()
        .unwrap();
    (state, claimed)
}

async fn login(server: &Server, headers: &HeaderMap, did: &str) -> Result<String, Error> {
    let pending = Login::start(server, headers, headers.contains_key(ACCOUNT), false).await?;
    let (state, claimed) = exchange(server, pending).await;
    claimed.finish(server, headers, &grant(did), &state).await
}

async fn call(server: &Arc<Server>, path: &str, headers: HeaderMap, body: &str) -> Response {
    let method = if path == "accounts" { Method::GET } else { Method::POST };
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/oauth/{path}"))
        .body(Body::from(body.to_owned()))
        .unwrap();
    *request.headers_mut() = headers;
    request.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    let response = server.router().oneshot(request).await.unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    if !response.status().is_success() && response.status() != StatusCode::BAD_GATEWAY {
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
    response
}

async fn response_body(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap()
}

fn changed(response: &Response) -> &str {
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    returned_cookie(response)
}

fn returned_cookie(response: &Response) -> &str {
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("; HttpOnly") && cookie.contains("; Secure") && !cookie.contains("Domain="));
    cookie
        .strip_prefix("__Host-motet_session=")
        .unwrap()
        .split_once(';')
        .unwrap()
        .0
}

async fn write(server: &Server, headers: &HeaderMap) -> Result<Caller, XrpcError> {
    let authenticate = server.authenticate(Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) })));
    authenticate(AuthenticationContext {
        auth: &std::sync::OnceLock::new(),
        headers,
        method: &Method::POST,
        uri: &"/xrpc/at.motet.pilot.createPost".parse().unwrap(),
        nsid: "at.motet.pilot.createPost",
    })
    .await
}

/// The selected browser credentials, not a DID lookup or stale tab, authorize
/// writes. A switch must also fence consent started before the first change.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn switches_fence_old_tabs_and_preserve_the_original_session() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let original = SessionRef::from_cookie(&alice).unwrap();
    let elsewhere = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let listing = call(&server, "accounts", headers(&both, BOB), "").await;
    let body = response_body(listing).await;
    assert_eq!(
        body,
        json!({"accounts":[{"did":BOB,"handle":"bob.example"},{"did":ALICE,"handle":"alice.example"}]})
    );
    let mut missing = headers(&both, BOB);
    missing.remove(ACCOUNT);
    let mut duplicate = headers(&both, BOB);
    duplicate.append(ACCOUNT, HeaderValue::from_static(BOB));
    for wrong in [
        missing,
        duplicate,
        headers(&alice, ALICE),
        headers(&both, ALICE),
        headers(active(&both), BOB),
    ] {
        assert!(matches!(write(&server, &wrong).await, Err(XrpcError::AuthRequired)));
    }
    assert!(matches!(write(&server, &headers(&both, BOB)).await, Ok(Caller::AppviewSession { did, .. }) if did == BOB));
    let another = call(&server, "switch", headers(&elsewhere, ALICE), "did=did:web:bob.example").await;
    assert_eq!(another.status(), StatusCode::CONFLICT);
    let switched = call(&server, "switch", headers(&both, BOB), "did=did:web:alice.example").await;
    let back = headers(changed(&switched), ALICE);
    assert_eq!(SessionRef::from_cookie(session_cookie(&back).unwrap()), Some(original));
    assert!(matches!(write(&server, &back).await, Ok(Caller::AppviewSession { did, .. }) if did == ALICE));
    assert!(!server.store.install_consent(&original, 0, &grant(ALICE)).await.unwrap());
    let logout = call(&server, "sign-out", back, "").await;
    let remaining = headers(changed(&logout), BOB);
    assert!(write(&server, &remaining).await.is_ok());
    assert!(write(&server, &headers(&both, BOB)).await.is_err());
    assert!(
        server
            .store
            .get_session_by_ref::<Grant>(&original)
            .await
            .unwrap()
            .is_none()
    );
    assert!(write(&server, &headers(&elsewhere, ALICE)).await.is_ok());
}

/// Waiting for revocation behind a stalled refresh must not strand the other
/// saved accounts. Even a gateway error must deliver their new cookie.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn unconfirmed_revocation_still_returns_the_remaining_account() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (resume, paused) = tokio::sync::oneshot::channel();
    let refresh = server.store.refresh(active(&both), 0, |grant: Grant| async move {
        entered.send(()).unwrap();
        paused.await.unwrap();
        Ok::<_, ()>(grant)
    });
    let logout = async {
        waiting.await.unwrap();
        let response = call(&server, "sign-out", headers(&both, BOB), "").await;
        resume.send(()).unwrap();
        response
    };
    let (result, response) = tokio::join!(refresh, logout);
    assert!(result.unwrap().is_none());
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert!(
        write(&server, &headers(returned_cookie(&response), ALICE))
            .await
            .is_ok()
    );
    assert!(write(&server, &headers(&both, BOB)).await.is_err());
}

/// Signing out must not promote a stalled refresh over a usable account,
/// or discard the refreshing account if its provider eventually replies.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn logout_prefers_a_ready_session_and_keeps_the_refreshing_one() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let chris = "did:web:chris.example";
    let three = login(&server, &headers(&both, BOB), chris).await.unwrap();
    let bob = SessionRef::from_cookie(active(&both)).unwrap();
    let generation = server
        .store
        .get_session_by_ref::<Grant>(&bob)
        .await
        .unwrap()
        .unwrap()
        .generation;
    let refresh = server.store.refresh_by_ref(&bob, generation, |grant: Grant| async {
        let logout = call(&server, "sign-out", headers(&three, chris), "").await;
        let remaining = headers(changed(&logout), ALICE);
        assert!(write(&server, &remaining).await.is_ok());
        let accounts = response_body(call(&server, "accounts", remaining, "").await).await;
        assert_eq!(accounts["accounts"][1]["did"], BOB);
        Ok::<_, ()>(grant)
    });
    assert!(refresh.await.unwrap().is_some());
}

/// A delayed login must not bring a signed-out browser back, even with a copy
/// of the previous credentials. Concurrent switches may not both succeed.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_one_change_wins_and_sign_out_all_fences_in_flight_adds() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let switch = || call(&server, "switch", headers(&both, BOB), "did=did:web:alice.example");
    let (a, b) = tokio::join!(switch(), switch());
    let (won, lost) = if a.status().is_success() { (a, b) } else { (b, a) };
    assert_eq!(lost.status(), StatusCode::CONFLICT);
    let current = headers(changed(&won), ALICE);
    let pending = Login::start(&server, &current, true, false).await.unwrap();
    let (state, pending) = exchange(&server, pending).await;
    let cleared = call(&server, "sign-out-all", current.clone(), "").await;
    assert_eq!(changed(&cleared), "");
    assert!(matches!(
        pending
            .finish(&server, &current, &grant("did:web:chris.example"), &state)
            .await,
        Err(Error::Changed)
    ));
    assert!(write(&server, &current).await.is_err());
    assert!(
        server
            .store
            .get_session::<Grant>(active(&both))
            .await
            .unwrap()
            .is_none()
    );
}

/// A delayed provider reply cannot bring back a signed-out browser. Both
/// attempts saw no session cookie, so checking the previous account is not enough.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_superseded_exchange_cannot_create_a_session_after_logout() {
    let server = setup().await;
    let anonymous = bound(HeaderMap::new());
    let first = Login::start(&server, &anonymous, false, false).await.unwrap();
    let (old_state, first) = exchange(&server, first).await;
    let second = Login::start(&server, &anonymous, false, false).await.unwrap();
    let (state, second) = exchange(&server, second).await;
    let bob = second.finish(&server, &anonymous, &grant(BOB), &state).await.unwrap();
    let cleared = call(&server, "sign-out-all", headers(&bob, BOB), "").await;
    assert_eq!(changed(&cleared), "");
    assert!(matches!(
        first.finish(&server, &anonymous, &grant(ALICE), &old_state).await,
        Err(Error::Changed)
    ));
    assert!(
        server
            .store
            .find_account_session::<Grant>(ALICE, |g| &g.did)
            .await
            .unwrap()
            .is_none()
    );
}

/// A slow PAR must not displace a newer login or revive a cancelled start.
/// Both starts have the same login cookie but no signed-in session yet.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn late_provider_starts_cannot_replace_or_reopen_the_browser_login() {
    let server = setup().await;
    let anonymous = bound(HeaderMap::new());
    let start = || Login::start(&server, &anonymous, false, false);
    let (old, slow) = start().await.unwrap();
    let current = start().await.unwrap();
    assert!(!slow.activate(&server.store, &generate_state(), &old).await.unwrap());
    let (state, pending) = exchange(&server, current).await;
    let bob = pending.finish(&server, &anonymous, &grant(BOB), &state).await.unwrap();

    // Another tab started before the session cookie reached this browser.
    let (late, cancelled) = start().await.unwrap();
    let cleared = call(&server, "sign-out-all", bound(headers(&bob, BOB)), "").await;
    assert_eq!(changed(&cleared), "");
    assert!(
        !cancelled
            .activate(&server.store, &generate_state(), &late)
            .await
            .unwrap()
    );
}

/// The deadline still applies while waiting on a provider. An expired
/// attempt must not prevent the next sign-in in this browser.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_fresh_login_can_replace_an_expired_exchange() {
    let server = setup().await;
    let anonymous = bound(HeaderMap::new());
    let pending = Login::start(&server, &anonymous, false, false).await.unwrap();
    let (state, pending) = exchange(&server, pending).await;
    let expire = || sqlx::query("UPDATE service.oauth_pending_logins SET expires_at = now()").execute(&server.pool);
    expire().await.unwrap();
    assert!(matches!(
        pending.finish(&server, &anonymous, &grant(ALICE), &state).await,
        Err(Error::Changed)
    ));
    let (late, slot) = Login::start(&server, &anonymous, false, false).await.unwrap();
    expire().await.unwrap();
    assert!(!slot.activate(&server.store, &generate_state(), &late).await.unwrap());
    let fresh = Login::start(&server, &anonymous, false, false).await.unwrap();
    let (state, fresh) = exchange(&server, fresh).await;
    let cookie = fresh.finish(&server, &anonymous, &grant(BOB), &state).await.unwrap();
    assert!(write(&server, &headers(&cookie, BOB)).await.is_ok());
}

/// Neither duplicate DIDs nor overflow may silently replace a saved grant.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn enrollment_is_explicit_bounded_and_non_destructive() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let mut current = headers(&alice, ALICE);
    assert!(matches!(login(&server, &current, ALICE).await, Err(Error::Duplicate)));
    for did in [
        BOB,
        "did:web:chris.example",
        "did:web:dee.example",
        "did:web:eli.example",
    ] {
        current = headers(&login(&server, &current, did).await.unwrap(), did);
    }
    let response = call(&server, "sign-up", current.clone(), "add=true").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = response_body(response).await;
    assert_eq!(body["reason"], "limit");
    let switched = call(&server, "switch", current, "did=did:web:alice.example").await;
    assert!(write(&server, &headers(changed(&switched), ALICE)).await.is_ok());
}

/// Expiry must not turn a saved account into the active one or prevent a
/// fresh login. A stale page cannot sign the replacement out, even same-site.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn an_expired_selection_never_authorizes_a_saved_account() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let bob = SessionRef::from_cookie(active(&both)).unwrap();
    sqlx::query("UPDATE service.oauth_sessions SET expires_at = now() WHERE id = $1")
        .bind(bob.as_bytes())
        .execute(&server.pool)
        .await
        .unwrap();
    let denied = call(&server, "switch", headers(&both, BOB), "did=did:web:alice.example").await;
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    let mut stale = headers(&both, BOB);
    stale.remove(ACCOUNT);
    let listing = call(&server, "accounts", stale.clone(), "").await;
    let body = response_body(listing).await;
    assert_eq!(body, json!({"accounts":[]}));
    let warning = call(&server, "sign-up", stale.clone(), "").await;
    assert_eq!(warning.status(), StatusCode::CONFLICT);
    let body = response_body(warning).await;
    assert_eq!(body["reason"], "replace");
    let original = SessionRef::from_cookie(&alice).unwrap();
    assert!(
        server
            .store
            .get_session_by_ref::<Grant>(&original)
            .await
            .unwrap()
            .is_some()
    );
    let replacement = Login::start(&server, &stale, false, true).await.unwrap();
    let (login_state, replacement) = exchange(&server, replacement).await;
    let fresh = replacement
        .finish(&server, &stale, &grant(ALICE), &login_state)
        .await
        .unwrap();
    assert!(
        server
            .store
            .get_session_by_ref::<Grant>(&original)
            .await
            .unwrap()
            .is_none()
    );
    let stale_logout = call(&server, "sign-out", headers(&fresh, BOB), "").await;
    assert_eq!(stale_logout.status(), StatusCode::CONFLICT);
    let mut sibling = headers(&fresh, ALICE);
    sibling.insert(header::ORIGIN, HeaderValue::from_static("https://other.example.test"));
    let forged = call(&server, "sign-out-all", sibling, "").await;
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);
    assert!(write(&server, &headers(&fresh, ALICE)).await.is_ok());
}
