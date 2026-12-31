use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::{Duration, Utc};
use object_store::memory::InMemory;
use serde_json::json;
use tower::ServiceExt as _;

use super::projected;
use crate::MIGRATOR;
use crate::archive::Archive;
use crate::auth::accounts::tests::setup;
use crate::auth::{SESSION_COOKIE, accounts};
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

/// A failed session lookup must not tell the browser to sign out. Only a
/// successful check can distinguish a revoked cookie from an active one.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn player_search_distinguishes_sign_out_from_a_session_store_outage() {
    let server = setup().await;
    let actor = "did:web:alice.example";
    let cookie = server
        .store
        .create_session(&json!({"did":actor}), Utc::now() + Duration::hours(1))
        .await
        .expect("browser session");
    server.store.revoke(&cookie).await.expect("sign out");
    let search = async || {
        let request = Request::post("/oauth/players")
            .header(header::ORIGIN, server.origin.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, format!("{SESSION_COOKIE}={cookie}"))
            .header(accounts::ACCOUNT, actor)
            .body(Body::from(r#"{"action":"suggest","query":"al"}"#))
            .expect("search request");
        let response = server.router().oneshot(request).await.expect("search response");
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        response.status()
    };
    assert_eq!(search().await, StatusCode::UNAUTHORIZED);
    server.pool.close().await;
    assert_eq!(search().await, StatusCode::SERVICE_UNAVAILABLE);
}

/// Tap identity events alone don't imply someone plays here. A broad scan
/// could also suggest inactive accounts or identities whose card was deleted.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_current_public_players_appear_in_suggestions_and_roster_labels() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("indexer");
    let mut events = Vec::new();
    let mut dids = Vec::new();
    for name in ["Current", "Removed", "Inactive", "Unknown", "Labelled", "Restricted"] {
        let did = format!("did:web:{name}.example");
        dids.push(did.clone());
        events.push(Event::Identity {
            did: did.clone(),
            handle: Some(format!("Player{name}.test")),
        });
        if name == "Unknown" {
            continue;
        }
        let mut card = RecordEvent {
            did: did.clone(),
            rev: "1".into(),
            collection: "at.motet.pilot.character".into(),
            rkey: "card".into(),
            action: Action::Create,
            cid: Some("first".into()),
            record: Some(json!({"$type":"at.motet.pilot.character"})),
        };
        if name == "Labelled" {
            card.record.as_mut().unwrap()["labels"] = json!({"values":[{"val":"!hide"}]});
        } else if name == "Restricted" {
            card.collection = "at.motet.pilot.post".into();
            card.record = Some(json!({"$type":card.collection,"world":"did:web:world.test"}));
        }
        events.push(Event::Record(card.clone()));
        if name == "Removed" {
            events.push(Event::Record(RecordEvent {
                rev: "2".into(),
                action: Action::Delete,
                cid: None,
                record: None,
                ..card
            }));
        } else if name == "Inactive" {
            events.push(Event::Account {
                did,
                active: false,
                status: Some("deactivated".into()),
            });
        }
    }
    indexer.ingest(&events).await.expect("public cards");
    assert_eq!(projected(&pool, "play", &[]).await.unwrap().len(), 2);
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started,reads_restricted) VALUES ('did:web:world.test','{}',true)")
        .execute(&pool)
        .await
        .unwrap();
    for rows in [projected(&pool, "play", &[]).await, projected(&pool, "", &dids).await] {
        let rows = rows.expect("projected players");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().expect("only current card").did, "did:web:Current.example");
    }
    assert!(projected(&pool, "other", &[]).await.expect("other prefix").is_empty());
}
