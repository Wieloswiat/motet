use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::public_actors;
use crate::archive::Archive;
use crate::auth::accounts::tests::setup;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

/// Returning the provider's JSON directly could expose opted-out profiles,
/// remote image URLs or an invalid handle as an apparent login destination.
#[test]
fn a_directory_can_only_suggest_public_accounts_with_real_handles() {
    let body = json!({"actors":[
        {"did":"did:web:a.example", "handle":"alba.test", "displayName":"Alba",
         "avatar":"https://images.example/a.png", "description":"unrelated"},
        {"did":"did:web:b.example", "handle":"albert.test", "labels":[{"val":"!no-unauthenticated"}]},
        {"did":"did:web:c.example", "handle":"handle.invalid"},
        {"did":"did:web:d.example", "handle":"https://host.test"},
        {"did":"not-a-did", "handle":"alice.test"}
    ]});
    let result = public_actors(body.to_string().as_bytes()).expect("public actor search");
    assert_eq!(
        json!(result),
        json!([
            {"did":"did:web:a.example", "handle":"alba.test", "displayName":"Alba"}
        ])
    );
}

/// A login hint must not reveal private membership, a past profile, or anything
/// about the account signed in on this browser. Check the anonymous HTTP path.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn anonymous_hints_find_only_current_public_profiles_and_never_resolve_players() {
    let server = setup().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(server.pool.clone(), &archive).await.expect("indexer");
    let mut events = Vec::new();
    for id in ["visible", "removed", "hidden", "suspended", "unpublished"] {
        let did = format!("did:web:{id}.test");
        events.push(Event::Identity {
            did: did.clone(),
            handle: Some(format!("river-{id}.test")),
        });
        if id == "unpublished" {
            continue;
        }
        let collection = "at.motet.pilot.profile";
        let mut profile = json!({"$type":collection,"createdAt":"2026-01-02T03:04:05Z","displayName":"Ada"});
        if id == "hidden" {
            profile["labels"] = json!({"values":[{"val":"!hide"}]});
        }
        let record = RecordEvent {
            did: did.clone(),
            rev: "1".into(),
            collection: collection.into(),
            rkey: "self".into(),
            action: Action::Create,
            cid: Some(
                atproto_dasl::compute_cid_from_json(&profile)
                    .expect("profile CID")
                    .to_string(),
            ),
            record: Some(profile),
        };
        events.push(Event::Record(record.clone()));
        if id == "removed" {
            events.push(Event::Record(RecordEvent {
                rev: "2".into(),
                action: Action::Delete,
                cid: None,
                record: None,
                ..record
            }));
        } else if id == "suspended" {
            events.push(Event::Account {
                did,
                active: false,
                status: Some("suspended".into()),
            });
        }
    }
    indexer.ingest(&events).await.expect("profiles");
    let call = async |origin: &str, body: Value| {
        let request = Request::post("/oauth/sign-in-hints")
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let response = server.router().oneshot(request).await.expect("response");
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).expect("cache policy"),
            "no-store"
        );
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        response
    };
    let app = "https://app.example.test";
    for prefix in ["RIver", "ada"] {
        let response = call(app, json!({"source":"motet","query":prefix})).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024).await.expect("small reply");
        let matches: Value = serde_json::from_slice(&bytes).expect("public hints");
        assert_eq!(
            matches,
            json!([
                {"did":"did:web:visible.test", "handle":"river-visible.test", "displayName":"Ada"}
            ])
        );
    }
    let denied = call("https://other.example", json!({"source":"motet","query":"river"})).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    for body in [
        json!({"source":"bluesky","query":"ad"}),
        json!({"source":"bluesky","query":"river.TEST."}),
        json!({"source":"motet","query":"PDS-ABCD23456X"}),
        json!({"source":"motet","query":"abcdefghijklabcdefghijkl"}),
        json!({"source":"bluesky","query":"ABCDE-FGHJK"}),
        json!({"source":"bluesky","query":"12345678"}),
        json!({"source":"motet","query":"abcd-1234-Efgh-5678"}),
        json!({"source":"bluesky","query":"eyJabc.def.ghij"}),
        json!({"source":"bluesky","query":"ada@example.test"}),
        json!({"source":"motet","query":"ada","world":"another"}),
        json!({"source":"resolve","query":"ada.test"}),
    ] {
        assert_eq!(call(app, body).await.status(), StatusCode::BAD_REQUEST);
    }
}
