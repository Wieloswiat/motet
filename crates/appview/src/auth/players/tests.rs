use std::sync::Arc;

use object_store::memory::InMemory;
use serde_json::json;

use super::projected;
use crate::MIGRATOR;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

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
    for name in ["Current", "Removed", "Inactive", "Unknown"] {
        let did = format!("did:web:{name}.example");
        dids.push(did.clone());
        events.push(Event::Identity {
            did: did.clone(),
            handle: Some(format!("Player{name}.test")),
        });
        if name == "Unknown" {
            continue;
        }
        let card = RecordEvent {
            did: did.clone(),
            rev: "1".into(),
            collection: "at.motet.pilot.character".into(),
            rkey: "card".into(),
            action: Action::Create,
            cid: Some("first".into()),
            record: Some(json!({"$type":"at.motet.pilot.character"})),
        };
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
    for rows in [projected(&pool, "play", &[]).await, projected(&pool, "", &dids).await] {
        let rows = rows.expect("projected players");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().expect("only current card").did, "did:web:Current.example");
    }
    assert!(projected(&pool, "other", &[]).await.expect("other prefix").is_empty());
}
