use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use motet_net::{Fetcher, Policy};
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;

use super::{Directory, Player};

#[derive(Deserialize)]
struct Lookup {
    repo: String,
}

async fn serve(app: Router) -> (String, Fetcher, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let address = listener.local_addr().expect("address");
    let service = tokio::spawn(async move { axum::serve(listener, app).await.expect("test service") });
    let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback fetcher");
    (format!("http://{address}"), fetcher, service)
}

/// A player without a post is discoverable, but a stale or mismatched
/// PDS description must not assign another account's handle to their DID.
#[tokio::test]
async fn hosted_hints_require_current_matching_public_repositories() {
    let app = Router::new()
        .route(
            "/xrpc/com.atproto.sync.listRepos",
            get(async || {
                Json(json!({"repos":[
                    {"did":"did:web:active.test", "active":true},
                    {"did":"did:web:inactive.test", "active":false},
                    {"did":"did:web:suspended.test", "active":true, "status":"suspended"},
                    {"did":"did:web:changed.test", "active":true},
                    {"did":"did:web:invalid.test", "active":true}
                ]}))
            }),
        )
        .route(
            "/xrpc/com.atproto.repo.describeRepo",
            get(async |Query(request): Query<Lookup>| {
                let did = match request.repo.as_str() {
                    "did:web:changed.test" => "did:web:other.test",
                    id => id,
                };
                Json(json!({"did":did, "handle":"player.test", "handleIsCorrect":did != "did:web:invalid.test"}))
            }),
        );
    let (provider, fetcher, service) = serve(app).await;
    let directory = Directory::default();
    let stale = Player {
        did: "did:web:inactive.test".into(),
        handle: "player.test".into(),
    };
    super::refresh(&directory.0, &provider, &fetcher).await;
    service.abort();
    let results = directory.select("play", &[], vec![stale]);
    assert_eq!(results.len(), 1);
    assert_eq!(results.first().expect("current account").did, "did:web:active.test");
}

/// A failed listing must neither erase a verified hint nor hide new signups
/// for a minute. Concurrent bylines must not fan out into per-reader queries.
#[tokio::test]
async fn new_bylines_share_a_public_refresh_after_an_outage() {
    let listings = Arc::new(AtomicUsize::new(0));
    let pages = Arc::clone(&listings);
    let (requests, mut received) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route(
            "/xrpc/com.atproto.sync.listRepos",
            get(async move || {
                let mut repos = vec![json!({"did":"did:web:old.test", "active":true})];
                match pages.fetch_add(1, Ordering::Relaxed) {
                    0 => (),
                    1 => return Err(StatusCode::SERVICE_UNAVAILABLE),
                    _ => repos.push(json!({"did":"did:web:new.test", "active":true})),
                }
                Ok(Json(json!({"repos":repos})))
            }),
        )
        .route(
            "/xrpc/com.atproto.repo.describeRepo",
            get(async move |Query(request): Query<Lookup>| {
                let handle = request.repo.strip_prefix("did:web:").expect("test DID");
                let response = json!({"did":request.repo, "handle":handle, "handleIsCorrect":true});
                requests.send(request.repo).expect("record lookup");
                Json(response)
            }),
        );
    let (provider, fetcher, service) = serve(app).await;
    let directory = Directory::default();
    let old = ["did:web:old.test".into()];
    let authors = ["did:web:new.test".into(), "did:web:elsewhere.test".into()];
    directory.update(&provider, &fetcher, &old).await;
    assert_eq!(received.try_recv().expect("initial lookup"), old[0]);

    // Advance the request cooldown without expiring the original handle.
    let later = || {
        directory
            .0
            .send_modify(|s| s.started = Some(Instant::now() - Duration::from_secs(3)));
    };
    later();
    directory.update(&provider, &fetcher, &authors).await;
    assert_eq!(directory.select("", &old, vec![]).len(), 1);
    later();
    tokio::join!(
        directory.update(&provider, &fetcher, &authors),
        directory.update(&provider, &fetcher, &authors)
    );
    service.abort();
    let results = directory.select("", &authors, vec![]);
    assert_eq!(results.len(), 1);
    assert_eq!(results.first().expect("new byline").handle, "new.test");
    assert_eq!(listings.load(Ordering::Relaxed), 3);
    assert_eq!(received.try_recv().expect("only the newcomer"), authors[0]);
    assert!(received.try_recv().is_err());
}
