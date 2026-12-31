use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Method, Request};
use motet_net::{Fetcher, Policy, identity::DidResolver};
use motet_xrpc::Caller;
use motet_xrpc::server::AuthenticationContext;
use serde_json::Value;
use tower::ServiceExt as _;

use super::*;
use crate::auth::{generate_state, session_cookie};

mod inbox_email;

const APP: &str = "https://app.example.test";
const ALICE: &str = "did:web:alice.example";
const BOB: &str = "did:web:bob.example";

pub(in crate::auth) async fn setup() -> Arc<Server> {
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
    let pending = Login::start(
        server,
        headers,
        if headers.contains_key(ACCOUNT) {
            Mode::Add
        } else {
            Mode::SignIn
        },
    )
    .await?;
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
    let mut body = response_body(listing).await;
    let since = body["accounts"][0]
        .as_object_mut()
        .unwrap()
        .remove("signedInAt")
        .unwrap();
    assert!(since.as_str().unwrap().parse::<DateTime<Utc>>().unwrap() <= Utc::now());
    assert_eq!(
        body,
        json!({"accounts":[
            {"did":BOB,"handle":"bob.example","accountHost":"pds.example"},
            {"did":ALICE,"handle":"alice.example"}
        ]})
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

/// A queued activity page must not outlive the account or grant that requested
/// it. A refresh can remove an optional RPC without changing the browser cookie.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn activity_requires_the_selected_players_current_permission() {
    const METHOD: &str = motet_lexicons::at_motet_pilot_play_listactivity::NSID;
    const TENOR: &str = "did:web:tenor.example";
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let mut scoped = grant(ALICE);
    scoped.scope = format!("atproto rpc:{METHOD}?aud=*");
    let cookie = renew(&server, &bound(headers(&alice, ALICE)), &scoped).await.unwrap();
    let current = headers(&cookie, ALICE);
    server.check_browser_rpc(&current, ALICE, TENOR, METHOD).await.unwrap();
    let mut missing = current.clone();
    missing.remove(ACCOUNT);
    let mut duplicate = current.clone();
    duplicate.append(ACCOUNT, HeaderValue::from_static(ALICE));
    for wrong in [headers(&alice, ALICE), headers(&cookie, BOB), missing, duplicate] {
        assert!(matches!(
            server.check_browser_rpc(&wrong, ALICE, TENOR, METHOD).await,
            Err(XrpcError::AuthRequired)
        ));
    }

    let (_, session) = server.browser_session(&current).await.unwrap();
    let narrowed = server
        .store
        .refresh(active(&cookie), session.generation, |_: Grant| async {
            Ok::<_, ()>(grant(ALICE))
        })
        .await
        .unwrap();
    assert!(narrowed.is_some());
    assert!(write(&server, &current).await.is_ok());
    assert!(matches!(
        server.check_browser_rpc(&current, ALICE, TENOR, METHOD).await,
        Err(XrpcError::Protocol {
            name: "OAuthSessionRequired",
            ..
        })
    ));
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
    let pending = Login::start(&server, &current, Mode::Add).await.unwrap();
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
    let first = Login::start(&server, &anonymous, Mode::SignIn).await.unwrap();
    let (old_state, first) = exchange(&server, first).await;
    let second = Login::start(&server, &anonymous, Mode::SignIn).await.unwrap();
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
    let start = || Login::start(&server, &anonymous, Mode::SignIn);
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
    let pending = Login::start(&server, &anonymous, Mode::SignIn).await.unwrap();
    let (state, pending) = exchange(&server, pending).await;
    let expire = || sqlx::query("UPDATE service.oauth_pending_logins SET expires_at = now()").execute(&server.pool);
    expire().await.unwrap();
    assert!(matches!(
        pending.finish(&server, &anonymous, &grant(ALICE), &state).await,
        Err(Error::Changed)
    ));
    let (late, slot) = Login::start(&server, &anonymous, Mode::SignIn).await.unwrap();
    expire().await.unwrap();
    assert!(!slot.activate(&server.store, &generate_state(), &late).await.unwrap());
    let fresh = Login::start(&server, &anonymous, Mode::SignIn).await.unwrap();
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
    let replacement = Login::start(&server, &stale, Mode::ReplaceExpired).await.unwrap();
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

/// Adding a permission must replace only the selected grant. A delayed or
/// wrong-account callback cannot sign out a different player in the same browser.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn renewal_replaces_only_the_pinned_current_account() {
    let server = setup().await;
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let both = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let current = bound(headers(&both, BOB));
    assert!(matches!(server.can_manage_worlds(&current, BOB).await, Ok(false)));
    assert!(matches!(
        server.can_manage_worlds(&current, ALICE).await,
        Err(XrpcError::AuthRequired)
    ));
    let renew = || Login::start(&server, &current, Mode::Renew(BOB));
    assert!(matches!(
        Login::start(&server, &current, Mode::Renew(ALICE)).await,
        Err(Error::Changed)
    ));
    let (state, wrong) = exchange(&server, renew().await.unwrap()).await;
    assert!(matches!(
        wrong.finish(&server, &current, &grant(ALICE), &state).await,
        Err(Error::Changed)
    ));
    assert!(write(&server, &current).await.is_ok());

    let (state, renewal) = exchange(&server, renew().await.unwrap()).await;
    let mut updated = grant(BOB);
    updated.scope = super::super::login::SCOPE.into();
    let cookie = renewal.finish(&server, &current, &updated, &state).await.unwrap();
    let bob = headers(&cookie, BOB);
    assert!(matches!(server.can_manage_worlds(&bob, BOB).await, Ok(true)));
    assert!(matches!(
        server.can_manage_worlds(&current, BOB).await,
        Err(XrpcError::AuthRequired)
    ));
    assert!(write(&server, &current).await.is_err());
    assert!(write(&server, &bob).await.is_ok());
    let session = authenticate(&server.store, &cookie, true).await.unwrap().unwrap();
    assert_eq!(session.grant.scope, updated.scope);

    let (state, late) = exchange(&server, Login::start(&server, &bob, Mode::Renew(BOB)).await.unwrap()).await;
    let switched = call(&server, "switch", bob.clone(), "did=did:web:alice.example").await;
    let back = headers(changed(&switched), ALICE);
    assert!(matches!(
        late.finish(&server, &bob, &updated, &state).await,
        Err(Error::Changed)
    ));
    assert!(write(&server, &back).await.is_ok());
    assert_eq!(session_cookie(&back).unwrap(), alice);
}

/// The first update from a legacy single-session cookie must not require adding
/// the same account twice, or smuggle an unrelated action through the callback.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn legacy_renewal_needs_explicit_account_and_carries_only_a_path() {
    let server = setup().await;
    let original = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let current = headers(&original, ALICE);
    let mut unpinned = current.clone();
    unpinned.remove(ACCOUNT);
    let renew = "renew=true&identifier=did:web:alice.example";
    let missing = call(&server, "sign-in", unpinned, renew).await;
    assert_eq!(missing.status(), StatusCode::CONFLICT);
    for suffix in [
        "&add=true",
        "&replace=true",
        "&resume=true",
        "&returnTo=/play/continue%3Fattempt=private",
    ] {
        let response = call(&server, "sign-in", current.clone(), &format!("{renew}{suffix}")).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let pending = Login::start(&server, &current, Mode::Renew(ALICE)).await.unwrap();
    let (state, renewal) = exchange(&server, pending).await;
    let replacement = renewal.finish(&server, &current, &grant(ALICE), &state).await.unwrap();
    assert_ne!(replacement, original);
    assert_eq!(active(&replacement), original);
    assert!(write(&server, &headers(&replacement, ALICE)).await.is_ok());
    // The bare secret did not change, but it must no longer sign anyone in.
    let mut unpinned = current.clone();
    unpinned.remove(ACCOUNT);
    for stale in [current, unpinned] {
        assert!(write(&server, &stale).await.is_err());
        assert!(server.browser_session(&stale).await.is_err());
    }
}

async fn renew(server: &Server, headers: &HeaderMap, updated: &Grant) -> Result<String, Error> {
    let pending = Login::start(server, headers, Mode::Renew(&updated.did)).await?;
    let (state, claimed) = exchange(server, pending).await;
    claimed.finish(server, headers, updated, &state).await
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Saved {
    id: Vec<u8>,
    sealed: Vec<u8>,
    generation: i64,
    expires_at: DateTime<Utc>,
}

async fn saved(server: &Server, reference: &SessionRef) -> Saved {
    sqlx::query_as("SELECT id, sealed, generation, expires_at FROM service.oauth_sessions WHERE id = $1")
        .bind(reference.as_bytes())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// A full browser must be able to renew one account without touching the other
/// four. Work authorized before the renewal cannot use or replace the new grant.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn renewal_at_the_account_limit_keeps_every_session_and_fences_old_work() {
    let server = setup().await;
    let mut cookie = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let mut did = ALICE;
    for next in [
        BOB,
        "did:web:chris.example",
        "did:web:dee.example",
        "did:web:eli.example",
    ] {
        cookie = login(&server, &headers(&cookie, did), next).await.unwrap();
        did = next;
    }
    let old = headers(&cookie, did);
    let caller = write(&server, &old).await.unwrap();
    let (_, selected) = server.delegated_session(&caller, &old).await.unwrap();
    let secrets = cookie.rsplit_once('.').unwrap().0;
    let references: Vec<_> = secrets
        .split('.')
        .map(|secret| SessionRef::from_cookie(secret).unwrap())
        .collect();
    assert_eq!(references.len(), LIMIT);
    let mut before = Vec::new();
    for reference in &references {
        before.push(saved(&server, reference).await);
    }

    let mut updated = grant(did);
    updated.scope = super::super::login::SCOPE.into();
    let renewed = renew(&server, &old, &updated).await.unwrap();
    assert_eq!(renewed.rsplit_once('.').unwrap().0, secrets);
    assert_ne!(renewed, cookie);
    let current = headers(&renewed, did);
    assert_eq!(selected, references[0]);
    let after = saved(&server, &selected).await;
    assert_eq!(after.expires_at, before[0].expires_at);
    assert!(after.generation > before[0].generation);
    for (reference, before) in references.iter().zip(&before).skip(1) {
        assert_eq!(&saved(&server, reference).await, before);
    }

    assert!(write(&server, &old).await.is_err());
    assert!(server.delegated_session(&caller, &old).await.is_err());
    // A scene lookup can return after renewal, with the original session id still live.
    assert!(matches!(
        server.lock_write_session(&caller, &old, selected).await,
        Err(XrpcError::AuthRequired)
    ));
    assert!(server.lock_write_session(&caller, &current, selected).await.is_ok());
    assert_eq!(server.delegated_session(&caller, &current).await.unwrap().1, selected);
    assert!(
        !server
            .store
            .install_consent(&selected, before[0].generation, &grant(did))
            .await
            .unwrap()
    );
    let live = authenticate(&server.store, &renewed, true).await.unwrap().unwrap();
    assert_eq!(live.grant.scope, updated.scope);
}

/// Updating permissions must not strand a private post whose outcome is
/// unknown. The scene choice survives too, but needs its exact consent again.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn renewal_keeps_private_attempts_without_keeping_scene_consent() {
    let server = setup().await;
    let cookie = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let session = SessionRef::from_cookie(&cookie).unwrap();
    let attempt = Uuid::new_v4();
    let sealed = server
        .store
        .seal_members_post(session, attempt, &"pinned record")
        .unwrap();
    sqlx::query(
        "INSERT INTO service.members_post_attempts (session_id, id, expires_at, sealed, outcome) \
         SELECT id, $2, expires_at, $3, '{}' FROM service.oauth_sessions WHERE id = $1",
    )
    .bind(session.as_bytes())
    .bind(attempt)
    .bind(sealed)
    .execute(&server.pool)
    .await
    .unwrap();
    let choice = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO service.members_scene_continuations \
             (session_id, id, expires_at, purpose, status, authorization_nonce, sealed) \
         SELECT id, $2, expires_at, 'read', 'authorizing', $2, '' FROM service.oauth_sessions WHERE id = $1",
    )
    .bind(session.as_bytes())
    .bind(choice)
    .execute(&server.pool)
    .await
    .unwrap();

    let mut current = headers(&cookie, ALICE);
    for from in ["authorizing", "ready"] {
        sqlx::query(
            "UPDATE service.members_scene_continuations SET status = $2, \
             authorization_nonce = CASE WHEN $2 = 'authorizing' THEN id END WHERE id = $1",
        )
        .bind(choice)
        .bind(from)
        .execute(&server.pool)
        .await
        .unwrap();
        current = headers(&renew(&server, &current, &grant(ALICE)).await.unwrap(), ALICE);
        let slot: (String, Option<Uuid>) = sqlx::query_as(
            "SELECT status, authorization_nonce FROM service.members_scene_continuations \
             WHERE session_id = $1 AND id = $2",
        )
        .bind(session.as_bytes())
        .bind(choice)
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert_eq!(slot, ("selected".into(), None));
    }

    let kept = SessionRef::from_cookie(session_cookie(&current).unwrap()).unwrap();
    let sealed: Vec<u8> = sqlx::query_scalar(
        "SELECT sealed FROM service.members_post_attempts \
         WHERE session_id = $1 AND id = $2 AND expires_at > clock_timestamp()",
    )
    .bind(kept.as_bytes())
    .bind(attempt)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    let pinned: String = server.store.open_members_post(kept, attempt, sealed).unwrap();
    assert_eq!(pinned, "pinned record");
}

/// Declining an update returns to the page that asked, not to a form for
/// adding another account, and leaves the original session as it was.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn an_unfinished_renewal_returns_to_its_page_and_changes_nothing() {
    let server = setup().await;
    let cookie = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let current = headers(&cookie, ALICE);
    let session = SessionRef::from_cookie(&cookie).unwrap();
    let before = saved(&server, &session).await;
    // A World DID with a port is legitimately encoded twice.
    let page = "/worlds/did%3Aweb%3Aworld.example%253A8443/manage";
    let elsewhere = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    for (presented, error, reason) in [
        (&cookie, "access_denied", "cancelled"),
        (&cookie, "server_error&return_to=//attacker.example", "failed"),
        (&elsewhere, "access_denied", "changed"),
    ] {
        let (browser, slot) = Login::start(&server, &current, Mode::Renew(ALICE)).await.unwrap();
        let state = generate_state();
        let pending = json!({
            "pending": {
                "expected_did": ALICE,
                "handle": "alice.example",
                "pds": "https://pds.example",
                "issuer": "https://pds.example",
                "authorization_endpoint": "https://pds.example/oauth/authorize",
                "token_endpoint": "https://pds.example/oauth/token",
                "pushed_authorization_request_endpoint": "https://pds.example/oauth/par",
                "revocation_endpoint": null,
                "state": state,
                "pkce_verifier": "private-verifier",
                "dpop_private_key": [3, 4, 5],
                "created_at": Utc::now().timestamp()
            },
            "browser": browser,
            "return_to": super::super::safe_return_path(APP, page).unwrap()
        });
        assert!(slot.activate(&server.store, &state, &pending).await.unwrap());
        let request = Request::get(format!(
            "/oauth/callback?state={state}&iss=https://pds.example&error={error}"
        ))
        .header(
            header::COOKIE,
            format!("{LOGIN_COOKIE}={}; {SESSION_COOKIE}={presented}", slot.binding),
        )
        .body(Body::empty())
        .unwrap();
        let response = server.router().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()[header::LOCATION], format!("{page}?renewal={reason}"));
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert_eq!(saved(&server, &session).await, before);
    }
    assert!(write(&server, &current).await.is_ok());
}

/// A provider reply cannot extend a login that ended while the user was away,
/// or overwrite a grant whose refresh token may already be spent.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn renewal_refuses_an_expired_or_refreshing_session() {
    let server = setup().await;
    let cookie = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let current = headers(&cookie, ALICE);
    let session = SessionRef::from_cookie(&cookie).unwrap();
    let pending = Login::start(&server, &current, Mode::Renew(ALICE)).await.unwrap();
    let (state, renewal) = exchange(&server, pending).await;
    let before = saved(&server, &session).await;
    for change in [
        "UPDATE service.oauth_sessions SET refreshing = true WHERE id = $1",
        "UPDATE service.oauth_sessions SET refreshing = false, expires_at = clock_timestamp() WHERE id = $1",
    ] {
        sqlx::query(change)
            .bind(session.as_bytes())
            .execute(&server.pool)
            .await
            .unwrap();
        assert!(matches!(
            renewal.finish(&server, &current, &grant(ALICE), &state).await,
            Err(Error::Changed)
        ));
        let after = saved(&server, &session).await;
        assert_eq!(
            (after.sealed, after.generation),
            (before.sealed.clone(), before.generation)
        );
    }
    assert!(matches!(
        Login::start(&server, &current, Mode::Renew(ALICE)).await,
        Err(Error::Changed)
    ));
}

async fn queue_alice_post(server: &Server, cookie: &str) -> SessionRef {
    let author = headers(cookie, ALICE);
    let caller = write(server, &author).await.unwrap();
    let (did, session) = server.delegated_session(&caller, &author).await.unwrap();
    let world = "did:web:world.example";
    let payload = json!({"stage": "publish", "world": world, "rkey": "3mabcdefghijk"});
    let tx = server.lock_write_session(&caller, &author, session).await.unwrap();
    crate::outbox::enqueue_public_post(tx, &did, "op", &payload, &json!({}), &session, world)
        .await
        .unwrap();
    session
}

/// A worker refused under the old permissions must not pause the post after
/// renewal resumed it. The session id is the same, so only the lease can tell.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_late_failure_cannot_pause_a_post_resumed_by_renewal() {
    let server = setup().await;
    let cookie = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let session = queue_alice_post(&server, &cookie).await;
    let old = crate::outbox::claim_post(&server.pool, "worker", None)
        .await
        .unwrap()
        .unwrap();
    renew(&server, &headers(&cookie, ALICE), &grant(ALICE)).await.unwrap();
    let refused = json!({"error": "forbidden"});
    assert!(
        !crate::outbox::pause(&server.pool, &old, "worker", &refused)
            .await
            .unwrap()
    );
    let resumed = crate::outbox::claim_post(&server.pool, "worker", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.id, old.id);
    assert_eq!(resumed.session_id.as_deref(), Some(session.as_bytes()));
    assert!(resumed.attempts > old.attempts);
}

/// Pinning the wrong browser or trusting the account index could revoke Bob.
/// A sign-out must also reach Alice when she is not the selected account.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn sign_out_everywhere_only_ends_the_selected_dids_sessions() {
    let server = setup().await;
    let bob = login(&server, &HeaderMap::new(), BOB).await.unwrap();
    let local = login(&server, &headers(&bob, BOB), ALICE).await.unwrap();
    let alice = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let away = login(&server, &headers(&alice, ALICE), BOB).await.unwrap();
    let remote = headers(&away, BOB);
    let here = headers(&local, ALICE);
    let mut missing = here.clone();
    missing.remove(ACCOUNT);
    let mut duplicate = here.clone();
    duplicate.append(ACCOUNT, HeaderValue::from_static(ALICE));
    let mut foreign = here.clone();
    foreign.insert(header::ORIGIN, HeaderValue::from_static("https://other.example.test"));
    for wrong in [
        missing,
        duplicate,
        foreign,
        headers(&local, BOB),
        headers(active(&local), ALICE),
    ] {
        let response = call(&server, "sign-out-everywhere", wrong, "").await;
        assert!(response.status().is_client_error());
    }
    assert!(write(&server, &here).await.is_ok());
    assert!(write(&server, &remote).await.is_ok());
    // One session predates the index. The other's hint does not match its sealed grant.
    sqlx::query(
        "UPDATE service.oauth_sessions SET account = CASE WHEN id = $1 THEN NULL ELSE $2 END WHERE id IN ($1, $3)",
    )
    .bind(SessionRef::from_cookie(&alice).unwrap().as_bytes())
    .bind(ALICE)
    .bind(SessionRef::from_cookie(active(&away)).unwrap().as_bytes())
    .execute(&server.pool)
    .await
    .unwrap();
    let response = call(&server, "sign-out-everywhere", here.clone(), "").await;
    let remaining = headers(changed(&response), BOB);
    assert!(write(&server, &remaining).await.is_ok());
    assert!(write(&server, &here).await.is_err());
    assert!(write(&server, &remote).await.is_ok());
    let accounts = response_body(call(&server, "accounts", remote.clone(), "").await).await;
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(accounts["accounts"][0]["did"], BOB);
    let denied = call(&server, "switch", remote, "did=did:web:alice.example").await;
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    assert!(server.store.get_session::<Grant>(&alice).await.unwrap().is_none());
}

/// The saved account must not become visible or active until the same selected
/// DID signs in again. Its new session cannot take over a private post retry.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_remote_browser_can_keep_saved_accounts_only_after_fresh_same_did_consent() {
    let server = setup().await;
    let local = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let bob = login(&server, &HeaderMap::new(), BOB).await.unwrap();
    let both = login(&server, &headers(&bob, BOB), ALICE).await.unwrap();
    let selected = SessionRef::from_cookie(active(&both)).unwrap();
    let attempt = Uuid::new_v4();
    let pinned = server.store.seal_members_post(selected, attempt, &"pending").unwrap();
    let kept = SessionRef::from_cookie(&bob).unwrap();
    let before = saved(&server, &kept).await;
    let mut remote = headers(&both, ALICE);
    remote.remove(ACCOUNT);
    let logout = call(&server, "sign-out-everywhere", headers(&local, ALICE), "").await;
    assert_eq!(changed(&logout), "");
    assert!(write(&server, &headers(&both, ALICE)).await.is_err());
    assert!(write(&server, &headers(&both, BOB)).await.is_err());
    let listing = call(&server, "accounts", remote.clone(), "").await;
    assert_eq!(response_body(listing).await, json!({"accounts": []}));
    let start = call(&server, "sign-in", remote.clone(), "identifier=alice.example").await;
    assert_eq!(start.status(), StatusCode::CONFLICT);
    let body = response_body(start).await;
    assert_eq!(body["reason"], "resume");
    assert!(!body.to_string().contains(BOB));
    let signup = call(&server, "sign-up", remote.clone(), "resume=true").await;
    assert_eq!(signup.status(), StatusCode::BAD_REQUEST);
    let resume = || Login::start(&server, &remote, Mode::Resume);
    let (state, wrong) = exchange(&server, resume().await.unwrap()).await;
    assert!(matches!(
        wrong.finish(&server, &remote, &grant(BOB), &state).await,
        Err(Error::Changed)
    ));
    let (state, fresh) = exchange(&server, resume().await.unwrap()).await;
    let new = fresh.finish(&server, &remote, &grant(ALICE), &state).await.unwrap();
    let restored = SessionRef::from_cookie(active(&new)).unwrap();
    assert!(
        server
            .store
            .open_members_post::<String>(restored, attempt, pinned)
            .is_err()
    );
    assert!(!server.store.install_consent(&selected, 0, &grant(ALICE)).await.unwrap());
    assert_eq!(saved(&server, &kept).await, before);
    let current = headers(&new, ALICE);
    assert!(write(&server, &current).await.is_ok());
    let switched = call(&server, "switch", current, "did=did:web:bob.example").await;
    assert!(write(&server, &headers(changed(&switched), BOB)).await.is_ok());
}

/// A failed refresh used to discard its entire session unconditionally.
/// If sign-out already won, its receipt must survive for the other accounts.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn failed_refresh_cannot_strand_saved_accounts_after_remote_sign_out() {
    let server = setup().await;
    let local = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let bob = login(&server, &HeaderMap::new(), BOB).await.unwrap();
    let both = login(&server, &headers(&bob, BOB), ALICE).await.unwrap();
    let failed = server
        .store
        .refresh(active(&both), 0, |_: Grant| async {
            let response = call(&server, "sign-out-everywhere", headers(&local, ALICE), "").await;
            assert_eq!(changed(&response), "");
            Err::<Grant, _>(())
        })
        .await;
    assert!(matches!(failed, Err(store::StoreError::Refresh)));
    let mut guest = headers(&both, ALICE);
    guest.remove(ACCOUNT);
    assert!(write(&server, &headers(&both, ALICE)).await.is_err());
    let pending = Login::start(&server, &guest, Mode::Resume).await.unwrap();
    let (state, pending) = exchange(&server, pending).await;
    let fresh = pending.finish(&server, &guest, &grant(ALICE), &state).await.unwrap();
    let switched = call(&server, "switch", headers(&fresh, ALICE), "did=did:web:bob.example").await;
    assert!(write(&server, &headers(changed(&switched), BOB)).await.is_ok());
}

/// A pending exchange has no session to revoke. A late reply must not sign
/// Alice in again, but an unrelated sign-in must still work.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn sign_out_everywhere_supersedes_even_unbound_and_legacy_logins_for_one_did() {
    let server = setup().await;
    let local = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let remote = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let current = headers(&remote, ALICE);
    let pending = Login::start(&server, &current, Mode::Renew(ALICE)).await.unwrap();
    let (state, renewal) = exchange(&server, pending).await;
    let guest = HeaderMap::new();
    let start = || Login::start(&server, &guest, Mode::SignIn);
    let (old_state, old) = exchange(&server, start().await.unwrap()).await;
    let (_, slot) = start().await.unwrap();
    let legacy = serde_json::from_value(json!({"previous":null, "signed_in":false, "add":false})).unwrap();
    let (legacy_state, legacy) = exchange(&server, (legacy, slot)).await;
    let (other_state, other) = exchange(&server, start().await.unwrap()).await;
    let (racing_state, racing) = exchange(&server, start().await.unwrap()).await;
    let alice = grant(ALICE);
    let (logout, result) = tokio::join!(
        call(&server, "sign-out-everywhere", headers(&local, ALICE), ""),
        racing.finish(&server, &guest, &alice, &racing_state)
    );
    assert_eq!(changed(&logout), "");
    match result {
        Ok(cookie) => assert!(write(&server, &headers(&cookie, ALICE)).await.is_err()),
        Err(error) => assert!(matches!(error, Error::Changed)),
    }
    assert!(matches!(
        renewal.finish(&server, &current, &alice, &state).await,
        Err(Error::Changed)
    ));
    for (state, late) in [(old_state, old), (legacy_state, legacy)] {
        assert!(matches!(
            late.finish(&server, &guest, &alice, &state).await,
            Err(Error::Changed)
        ));
    }
    let bob = other.finish(&server, &guest, &grant(BOB), &other_state).await.unwrap();
    assert!(write(&server, &headers(&bob, BOB)).await.is_ok());
    assert!(
        server
            .store
            .find_account_session::<Grant>(ALICE, |g| &g.did)
            .await
            .unwrap()
            .is_none()
    );
}

/// A refresh may return after sign-out. It must not restore delegated access,
/// and a late worker must not leave the author's public post paused forever.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn remote_sign_out_fences_refresh_without_losing_the_outbox_claim() {
    let server = setup().await;
    let local = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let remote = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let session = queue_alice_post(&server, &remote).await;
    let job = crate::outbox::claim_post(&server.pool, "worker", None)
        .await
        .unwrap()
        .unwrap();
    let refreshed = server
        .store
        .refresh(&remote, 0, |grant: Grant| async {
            let response = call(&server, "sign-out-everywhere", headers(&local, ALICE), "").await;
            assert_eq!(changed(&response), "");
            Ok::<_, ()>(grant)
        })
        .await
        .unwrap();
    assert!(refreshed.is_none());
    for id in [session, SessionRef::from_cookie(&local).unwrap()] {
        let after = saved(&server, &id).await;
        assert_eq!(server.store.open_reentry(id, after.sealed.clone()).unwrap(), ALICE);
        assert!(server.store.session_identity::<Grant>(id, after.sealed).is_err());
    }
    assert!(
        server
            .store
            .get_session_by_ref::<Grant>(&session)
            .await
            .unwrap()
            .is_none()
    );
    let fresh = login(&server, &HeaderMap::new(), ALICE).await.unwrap();
    let author = SessionRef::from_cookie(&fresh).unwrap();
    assert!(
        crate::outbox::pause(&server.pool, &job, "worker", &json!({"error":"forbidden"}))
            .await
            .unwrap()
    );
    let resumed = crate::outbox::claim_post(&server.pool, "worker", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.id, job.id);
    assert_eq!(resumed.session_id.as_deref(), Some(author.as_bytes()));
}
