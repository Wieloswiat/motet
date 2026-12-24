use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::{Request as HttpRequest, header};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

use super::*;

const OPERATOR: &str = "did:plc:abcdefghijklmnopqrstuvwx";
const OTHER: &str = "did:plc:abcdefghijklmnopqrstuvwy";
const REVOKE: &str = r#"{"code":"pds-abcdefghij"}"#;

async fn setup(upstream: Router) -> Router {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pds = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = proxy::router("x".repeat(32), "test-admin".into(), pds).unwrap();
    let mut admin = Invitations::new(OPERATOR, "x".repeat(32)).unwrap();
    admin.origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let service = Service::new(Arc::new(|request| {
        let caller = match request
            .headers
            .get("test-caller")
            .map(axum::http::HeaderValue::as_bytes)
        {
            Some(b"operator" | b"navigation") => session(OPERATOR),
            Some(b"other") => session(OTHER),
            Some(b"service") => Caller::Service {
                did: OPERATOR.into(),
                lxm: request.nsid.into(),
                audience: "did:web:motet.test".into(),
                jti: None,
                expires_at: u64::MAX,
            },
            _ => Caller::Anonymous,
        };
        Box::pin(async move { Ok(caller) })
    }));
    register(service, Arc::new(admin)).into_router(()).unwrap()
}

fn session(did: &str) -> Caller {
    Caller::AppviewSession {
        did: did.into(),
        handle: "operator.motet.test".into(),
    }
}

async fn call(router: &Router, caller: &str, method: &str, body: &'static str) -> Response {
    let request = HttpRequest::builder()
        .method(if body.is_empty() { "GET" } else { "POST" })
        .uri(format!("/xrpc/{method}"))
        .header("test-caller", caller)
        .header(header::COOKIE, "session=browser-secret");
    let request = match caller {
        "navigation" => request,
        "other" => request.header("x-motet-account", OTHER),
        _ => request.header("x-motet-account", OPERATOR),
    }
    .body(Body::from(body))
    .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

/// Relying on `AppviewSession` alone admits service tokens. Checking a handle
/// admits a new owner. Passing requests through also permits bulk revocation.
#[tokio::test]
async fn only_pinned_operators_can_issue_or_revoke_a_code() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let router = setup(Router::new().fallback(move || async move {
        seen.fetch_add(1, Ordering::SeqCst);
        StatusCode::OK
    }))
    .await;
    for (method, body) in [
        (list::NSID, ""),
        (create::NSID, "{}"),
        (create::NSID, r#"{"useCount":20}"#),
        (revoke::NSID, REVOKE),
    ] {
        for (caller, status) in [
            ("anonymous", StatusCode::UNAUTHORIZED),
            ("service", StatusCode::UNAUTHORIZED),
            ("navigation", StatusCode::UNAUTHORIZED),
            ("other", StatusCode::FORBIDDEN),
        ] {
            assert_eq!(call(&router, caller, method, body).await.status(), status);
        }
    }
    for (method, body) in [
        (create::NSID, r#"{"useCount":0}"#),
        (create::NSID, r#"{"useCount":101}"#),
        (create::NSID, r#"{"useCount":null}"#),
        (create::NSID, r#"{"useCount":1.5}"#),
        (create::NSID, r#"{"useCount":3,"forAccount":"did:plc:other"}"#),
        (create::NSID, "[2]"),
        (
            revoke::NSID,
            r#"{"code":"pds-abcdefghij","accounts":["did:plc:other"]}"#,
        ),
        (revoke::NSID, r#"{"code":"pds-abcdefghij\n"}"#),
    ] {
        assert_eq!(
            call(&router, "operator", method, body).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        call(&router, "operator", revoke::NSID, REVOKE).await.status(),
        StatusCode::OK
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// One missing field in either forwarding step could turn a shared code
/// into a single-use code, or silently change the operator's signup limit.
#[tokio::test]
async fn sharing_a_code_preserves_the_signup_limit_at_the_pds() {
    let (observed, mut forwarded) = tokio::sync::mpsc::unbounded_channel();
    let router = setup(Router::new().route(
        "/xrpc/com.atproto.server.createInviteCode",
        axum::routing::post(move |Json(body): Json<serde_json::Value>| async move {
            observed.send(body).unwrap();
            Json(json!({"code": "pds-abcdefghij"}))
        }),
    ))
    .await;
    for (body, limit) in [("{}", 1), (r#"{"useCount":2}"#, 2), (r#"{"useCount":100}"#, 100)] {
        let response = call(&router, "operator", create::NSID, body).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(forwarded.try_recv().unwrap(), json!({"useCount":limit}));
    }
}

/// A generic JSON proxy would disclose redemption identities, private error
/// details and cursors. Forwarded cookies would also expose the browser session.
#[tokio::test]
async fn list_exposes_status_but_not_players_and_errors_are_redacted() {
    let upstream = Router::new()
        .route(
            "/xrpc/com.atproto.admin.getInviteCodes",
            axum::routing::get(|headers: axum::http::HeaderMap| async move {
                assert!(!headers.contains_key(header::COOKIE));
                assert!(headers.contains_key(header::AUTHORIZATION));
                Json(json!({
                    "codes":[{"code":"pds-abcdefghij","available":0,"createdAt":"2026-12-01T00:00:00Z",
                    "disabled":false,"uses":[{"usedBy":OTHER}]}], "cursor":"private cursor"
                }))
            }),
        )
        .fallback(|| async { (StatusCode::FORBIDDEN, "private upstream error") });
    let router = setup(upstream).await;
    let response = call(&router, "operator", list::NSID, "").await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        json!({
            "invites":[{"code":"pds-abcdefghij","remaining":0,"createdAt":"2026-12-01T00:00:00Z","disabled":false}],
            "truncated":true
        })
    );
    let error = call(&router, "operator", create::NSID, "{}").await;
    assert_eq!(error.status(), StatusCode::BAD_GATEWAY);
    let body = to_bytes(error.into_body(), 4096).await.unwrap();
    assert!(!std::str::from_utf8(&body).unwrap().contains("private upstream error"));
}

/// A leaked invitation credential must not become an administrative tunnel, and
/// even a valid command must not carry a second account or a bulk operation.
#[tokio::test]
async fn sidecar_rejects_admin_paths_and_only_mints_one_unassigned_invite() {
    let pds = Router::new().route(
        "/xrpc/com.atproto.server.createInviteCode",
        axum::routing::post(
            |headers: axum::http::HeaderMap, Json(body): Json<serde_json::Value>| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Basic YWRtaW46dGVzdC1hZG1pbg==");
                assert!(!headers.contains_key(header::COOKIE));
                assert_eq!(body, json!({"useCount": 1}));
                Json(json!({"code": "pds-abcdefghij", "internal": "private"}))
            },
        ),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, pds).await.unwrap() });
    let credential = "x".repeat(32);
    let router = proxy::router(credential.clone(), "test-admin".into(), origin).unwrap();
    let send = |uri: &str, password: &str, payload| {
        let request = HttpRequest::post(uri)
            .header(header::AUTHORIZATION, format!("Bearer {password}"))
            .header(header::COOKIE, "session=browser-secret")
            .body(Body::from(payload))
            .unwrap();
        router.clone().oneshot(request)
    };
    let command = r#"{"action":"create"}"#;
    for (uri, password, payload, status) in [
        ("/invites", "wrong", command, StatusCode::UNAUTHORIZED),
        (
            "/xrpc/com.atproto.admin.getAccountInfo",
            &credential,
            command,
            StatusCode::NOT_FOUND,
        ),
        ("/invites?admin", &credential, command, StatusCode::BAD_REQUEST),
        (
            "/invites",
            &credential,
            r#"{"action":"create","useCount":101}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/invites",
            &credential,
            r#"{"action":"create","useCount":0}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/invites",
            &credential,
            r#"{"action":"create","useCount":2,"count":10}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            "/invites",
            &credential,
            r#"{"action":"revoke","code":"pds-abcdefghij","accounts":["test"]}"#,
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(send(uri, password, payload).await.unwrap().status(), status);
    }
    let response = send("/invites", &credential, command).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(to_bytes(response.into_body(), 128).await.unwrap(), REVOKE);
}
