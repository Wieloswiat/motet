use atproto_dasl::compute_cid_from_json;
use object_store::memory::InMemory;
use serde_json::{Value, json};

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use crate::indexer::Indexer;
use crate::projection;

const WORLD: &str = "did:plc:abcdefghijklmnopqrstuvwx";
const REV: &str = "current-settings";

fn owner() -> Settings {
    serde_json::from_value(json!({
        "world": WORLD, "revision": REV, "public": true, "membersOnly": false,
        "details": {"displayName": "Harbour", "joinPolicy": "invite", "config": {"theme": {"preset":"neon"}}}
    }))
    .unwrap()
}

fn cid(record: &Value) -> String {
    compute_cid_from_json(record).unwrap().to_string()
}

fn change(collection: &str, rev: &str, record: Option<Value>) -> Event {
    Event::Record(RecordEvent {
        did: WORLD.into(),
        collection: collection.into(),
        rkey: "self".into(),
        rev: rev.into(),
        action: if record.is_some() {
            Action::Update
        } else {
            Action::Delete
        },
        cid: record.as_ref().map(cid),
        record,
    })
}

/// Even if a private or stale editor still has the old public World open,
/// a matching projected name must not let it ask for previous themes.
#[tokio::test]
async fn only_current_public_settings_can_open_history() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://127.0.0.1:1/unused")
        .unwrap();
    let mut settings = owner();
    settings.public = false;
    settings.members_only = true;
    assert_eq!(earlier(&pool, settings, REV).await.unwrap_err(), XrpcError::NotFound);
    assert!(matches!(
        earlier(&pool, owner(), "stale").await,
        Err(XrpcError::Protocol { name: "Conflict", .. })
    ));
}

/// A late tombstone must cut history even after a recreation and replay.
/// Reading every pin would also leak labelled or mismatched settings.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_distinct_public_themes_after_the_last_deletion_survive_replay() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let space = format!("at:space/{WORLD}/group.opensocial.meta/self");
    let declaration = "group.opensocial.declaration";
    let profile = json!({"$type":"group.opensocial.profile", "displayName":"Harbour", "joinPolicy":"invite"});
    let profile_cid = cid(&profile);
    let config = |rev: &str, config: Value| {
        change(
            WorldConfig::NSID,
            rev,
            Some(json!({"$type":WorldConfig::NSID, "profileCid":profile_cid, "config":config})),
        )
    };
    indexer.ingest(&[
        change(declaration, "3l22222222222", Some(json!({"$type":declaration,"meta":space}))),
        Event::SpaceRecord(SpaceRecordEvent {
            space,
            did: WORLD.into(),
            collection: "group.opensocial.profile".into(),
            rkey: "self".into(),
            rev: "3l22222222223".into(),
            action: Action::Create,
            cid: Some(profile_cid.clone()),
            record: Some(profile),
        }),
        config("3l22222222224", json!({"theme":{"preset":"ashfall"}})),
        config("3l22222222226", json!({"theme":{"preset":"ledger"}})),
        config("3l22222222227", json!({"theme":{"preset":"hollow"}, "rules":"Do not include me"})),
        config("3l2222222222a", json!({"theme":{"preset":"ledger"}, "tags":["Fantasy"]})),
        config("3l2222222222b", json!({"theme":{"preset":"neon"}, "genre":"Drama"})),
        config("3l2222222222c", json!({"theme":{"preset":"vellum", "art":"unsupported"}})),
        change(WorldConfig::NSID, "3l2222222222d", Some(json!({
            "$type":WorldConfig::NSID,"profileCid":cid(&json!({"other":true})),"config":{"theme":{"preset":"vellum"}}
        }))),
        change(WorldConfig::NSID, "3l2222222222e", Some(json!({
            "$type":WorldConfig::NSID,"profileCid":profile_cid,"labels":[],"config":{"theme":{"preset":"kepler"}}
        }))),
        config("3l2222222222f", json!({"theme":{"preset":"neon"}})),
        change(WorldConfig::NSID, "3l22222222225", None),
    ]).await.unwrap();
    let expected = json!([
        {"rev":"3l2222222222a", "theme":{"preset":"ledger"}},
        {"rev":"3l22222222227", "theme":{"preset":"hollow"}}
    ]);
    let history = || earlier(&pool, owner(), REV);
    assert_eq!(serde_json::to_value(history().await.unwrap()).unwrap(), expected);
    let mut unindexed = owner();
    unindexed.details.config.as_mut().unwrap().theme = None;
    assert_eq!(earlier(&pool, unindexed, REV).await.unwrap_err(), XrpcError::NotFound);
    drop(indexer);
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(serde_json::to_value(history().await.unwrap()).unwrap(), expected);
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started,reads_restricted) VALUES ($1,'{}',true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(history().await.unwrap_err(), XrpcError::NotFound);
}
