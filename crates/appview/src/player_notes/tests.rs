use atproto_dasl::compute_cid_from_json;
use chrono::{Duration, Utc};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use crate::indexer::Indexer;

const ALICE: &str = "did:web:alice.example";
const BOB: &str = "did:web:bob.example";
const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";

fn command(fields: &Value) -> Result<Request, XrpcError> {
    Request::parse(&Input {
        body: serde_json::to_vec(fields).unwrap().into(),
        ..Input::default()
    })
}

/// A missing revision must not authorize creation. Counting characters
/// instead of bytes could exceed the storage bound for non-ASCII text.
#[test]
fn a_save_requires_bounded_text_an_exact_revision_and_an_explicit_world_check() {
    let body = "é".repeat(MAX_BYTES / 2);
    let mut save = json!({"actor":ALICE,"world":WORLD,"action":"save","body":body});
    assert!(command(&save).is_err());
    save["membersOnly"] = json!(true);
    assert!(command(&save).is_err());
    save["revision"] = json!(Uuid::nil());
    assert!(command(&save).is_ok());
    for (field, invalid) in [
        ("revision", Value::Null),
        ("revision", json!(Uuid::nil().simple().to_string())),
        ("membersOnly", Value::Null),
        ("body", json!(format!("{body}!"))),
        ("body", json!(" \n")),
        ("world", json!("an arbitrary key")),
        ("action", json!("get")),
        ("action", json!("delete")),
        ("title", json!("extra")),
    ] {
        let mut bad = save.clone();
        bad[field] = invalid;
        assert!(command(&bad).is_err(), "{field}");
    }
}

/// A copied ciphertext must not open for another player or World, or
/// become a protected posting draft under the same server key.
#[tokio::test]
async fn only_the_original_notebook_can_open_a_sealed_copy() {
    let store = SessionStore::new(PgPool::connect_lazy("postgres://localhost").unwrap(), [4; 32]);
    let key = store.notes_id(ALICE, WORLD);
    let saved = Saved {
        revision: Uuid::new_v4(),
        body: Some("under the bridge".into()),
    };
    for other in [
        store.notes_id(BOB, WORLD),
        store.notes_id(ALICE, "did:web:other.example"),
    ] {
        let bytes = store.seal_notes(&key, &saved).unwrap();
        assert!(store.open_notes::<Saved>(&other, bytes).is_err());
    }
    let bytes = store.seal_notes(&key, &saved).unwrap();
    assert!(store.open_draft::<Saved>(&key, bytes).is_err());
}

async fn login(store: &SessionStore, actor: &str) -> SessionRef {
    let cookie = store
        .create_session(&json!({"did":actor}), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    SessionRef::from_cookie(&cookie).unwrap()
}

fn record(body: Value) -> Event {
    Event::Record(RecordEvent {
        did: WORLD.into(),
        collection: body["$type"].as_str().unwrap().into(),
        rkey: "self".into(),
        rev: "3l22222222222".into(),
        action: Action::Create,
        cid: Some(compute_cid_from_json(&body).unwrap().to_string()),
        record: Some(body),
    })
}

async fn publish(indexer: &mut Indexer) -> String {
    let space = format!("at:space/{WORLD}/group.opensocial.meta/self");
    let profile = json!({"$type":"group.opensocial.profile", "displayName":"The watch", "joinPolicy":"invite"});
    let pin = compute_cid_from_json(&profile).unwrap().to_string();
    indexer
        .ingest(&[
            record(json!({"$type":"group.opensocial.declaration", "meta":space})),
            Event::SpaceRecord(SpaceRecordEvent {
                space,
                did: WORLD.into(),
                collection: "group.opensocial.profile".into(),
                rkey: "self".into(),
                rev: "3l22222222222".into(),
                action: Action::Create,
                cid: Some(pin.clone()),
                record: Some(profile),
            }),
        ])
        .await
        .unwrap();
    pin
}

/// A lost reply must not let an old create resurrect deleted text. A
/// stale session must not erase the copy another device needs to recover.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn two_devices_can_recover_the_current_copy_even_after_the_world_is_gone() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let store = SessionStore::new(pool.clone(), [4; 32]);
    let first = login(&store, ALICE).await;
    let second = login(&store, ALICE).await;
    let bob = login(&store, BOB).await;
    let run = async |session, fields: &Value| {
        let tx = pool.begin().await.unwrap();
        commit(tx, &store, session, command(fields).unwrap()).await
    };
    let get = json!({"actor":ALICE,"world":WORLD,"action":"get"});
    let text = "  The keeper’s secret.\r\n";
    let mut save = json!({"actor":ALICE,"world":WORLD,"action":"save","membersOnly":false,
        "revision":Uuid::nil(),"body":text});
    assert_eq!(run(first, &save).await.unwrap_err(), XrpcError::NotFound);
    let pin = publish(&mut indexer).await;
    let (a, b) = tokio::join!(run(first, &save), run(second, &save));
    let (ack, stale) = if let Ok(ack) = a { (ack, b) } else { (b.unwrap(), a) };
    assert_eq!(stale.unwrap_err(), conflict());
    assert!(ack.body.is_none());
    let mut other = get.clone();
    other["actor"] = json!(BOB);
    assert!(run(bob, &other).await.unwrap().body.is_none());
    assert_eq!(run(second, &get).await.unwrap().body.as_deref(), Some(text));
    let mut delete = json!({"actor":ALICE,"world":WORLD,"action":"delete","revision":ack.revision});
    let deleted = run(second, &delete).await.unwrap();
    assert_eq!(run(first, &save).await.unwrap_err(), conflict());
    save["revision"] = json!(deleted.revision);
    let next = run(first, &save).await.unwrap();
    assert_eq!(run(second, &delete).await.unwrap_err(), conflict());
    save["revision"] = json!(next.revision);
    delete["revision"] = json!(next.revision);
    indexer
        .ingest(&[record(json!({"$type":"at.motet.pilot.worldConfig", "profileCid":pin,
        "config":{"archived":true}}))])
        .await
        .unwrap();
    assert_eq!(run(first, &save).await.unwrap_err(), XrpcError::NotFound);
    indexer
        .ingest(&[Event::Account {
            did: WORLD.into(),
            active: false,
            status: None,
        }])
        .await
        .unwrap();
    sqlx::query("UPDATE service.oauth_sessions SET revoked = true WHERE id = $1")
        .bind(first.as_bytes())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(run(first, &get).await.unwrap_err(), XrpcError::AuthRequired);
    assert_eq!(run(first, &delete).await.unwrap_err(), XrpcError::AuthRequired);
    assert_eq!(run(second, &get).await.unwrap().body.as_deref(), Some(text));
    run(second, &delete).await.unwrap();
    assert!(run(second, &get).await.unwrap().body.is_none());
}
