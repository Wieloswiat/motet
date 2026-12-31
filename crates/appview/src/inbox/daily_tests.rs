use std::sync::Arc;

use chrono::{DateTime, Utc};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};

use super::{READ_SQL, daily_window};
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

pub(crate) const WORLD: &str = "did:plc:world";
const AUTHOR: &str = "did:plc:author";
const READER: &str = "did:web:reader.example";
const PAST: &str = "2000-01-01T00:00:00Z";
const FUTURE: &str = "2099-01-01T00:00:00Z";

async fn setup() -> (PgPool, Indexer) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    sqlx::query("INSERT INTO service.inbox_preferences(actor) VALUES ($1)")
        .bind(READER)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO service.inbox_subscriptions(actor, world, scene, following) VALUES ($1, $2, '', true)")
        .bind(READER)
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    (pool, indexer)
}

fn record(did: &str, rev: &str, cid: &str, value: Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        rev: rev.into(),
        collection: value["$type"].as_str().unwrap().into(),
        rkey: "room".into(),
        action: Action::Create,
        cid: Some(cid.into()),
        record: Some(value),
    })
}

fn post(rev: &str, cid: &str, created: &str) -> Event {
    record(
        AUTHOR,
        rev,
        cid,
        json!({"$type":"at.motet.pilot.post", "scene":"room", "world":WORLD,
               "register":"in-character", "body":"Arrival", "createdAt":created}),
    )
}

fn admission(rev: &str, cid: &str, post: &str, created: &str) -> Event {
    record(
        WORLD,
        rev,
        cid,
        json!({"$type":"at.motet.pilot.admission", "scene":"room", "author":AUTHOR,
               "place":{"epoch":0,"seq":1}, "createdAt":created,
               "post":{"uri":format!("at://{AUTHOR}/at.motet.pilot.post/room"), "cid":post}}),
    )
}

/// A reader verified at position zero should hear about the first post, even
/// when the author's clock puts it before verification.
pub(crate) async fn seed(indexer: &mut Indexer) {
    indexer.ingest(&[scene()]).await.unwrap();
    indexer
        .ingest(&[post("1", "text", PAST), admission("2", "a", "text", PAST)])
        .await
        .unwrap();
}

fn scene() -> Event {
    record(
        WORLD,
        "1",
        "scene",
        json!({"$type":"at.motet.pilot.scene", "title":"Room", "state":"open"}),
    )
}

async fn before_opt_in(indexer: &mut Indexer) {
    indexer
        .ingest(&[
            scene(),
            post("1", "text", FUTURE),
            admission("2", "a", "text", FUTURE),
            post("2", "edit", PAST),
        ])
        .await
        .unwrap();
}

async fn admit_edit(indexer: &mut Indexer) {
    let mut correction = admission("3", "b", "edit", PAST);
    if let Event::Record(r) = &mut correction {
        r.rkey = "correction".into();
        r.record.as_mut().unwrap()["replaces"] = json!("text");
    }
    indexer.ingest(&[correction]).await.unwrap();
}

async fn window(conn: &mut PgConnection, after: i64) -> Option<(i64, bool)> {
    window_at(conn, after, None).await
}

async fn window_at(conn: &mut PgConnection, after: i64, now: Option<DateTime<Utc>>) -> Option<(i64, bool)> {
    daily_window(conn, READER, after, now)
        .await
        .unwrap()
        .map(|w| (w.frontier, w.unread_id.is_some()))
}

/// Treating a fresh archive as if segment zero was already applied loses the
/// first qualifying activity for a reader who verified before ingestion.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn an_empty_archive_baseline_includes_the_first_batch() {
    let (pool, mut indexer) = setup().await;
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(window(&mut conn, -1).await, None);
    before_opt_in(&mut indexer).await;
    assert_eq!(window(&mut conn, -2).await, None);
    assert_eq!(window(&mut conn, -1).await, Some((0, true)));
    assert_eq!(window(&mut conn, 0).await, Some((0, false)));
}

/// Neither a correction nor redelivering a future-dated admission can notify
/// twice. Using the newest decision's archive position would send both.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_the_first_observation_of_the_exact_admission_can_trigger_mail() {
    let (pool, mut indexer) = setup().await;
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(window(&mut conn, 0).await, None);
    before_opt_in(&mut indexer).await;
    assert_eq!(window(&mut conn, 0).await, Some((0, false)));
    admit_edit(&mut indexer).await;
    assert_eq!(window(&mut conn, -1).await, Some((1, true)));
    assert_eq!(window(&mut conn, 0).await, Some((1, false)));
    assert_eq!(window(&mut conn, 1).await, Some((1, false)));
    assert_eq!(window(&mut conn, 2).await, None);
    indexer.ingest(&[admission("4", "a", "text", FUTURE)]).await.unwrap();
    assert_eq!(window(&mut conn, -1).await, Some((2, true)));
    assert_eq!(window(&mut conn, 0).await, Some((2, false)));
}

/// Checking raw admissions instead of the current Inbox would send mail
/// after a mute, a block, a read mark or a World's public read cutoff.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_visible_unread_inbox_events_can_trigger_mail() {
    let (pool, mut indexer) = setup().await;
    seed(&mut indexer).await;
    let mut conn = pool.acquire().await.unwrap();
    let silent = Some((1, false));
    assert_eq!(window(&mut conn, 0).await, Some((1, true)));
    let empty: &[&str] = &[];
    let author: &[&str] = &[AUTHOR];
    let word: &[&str] = &["arrival"];
    for (muted, blocked, words) in [(author, empty, empty), (empty, author, empty), (empty, empty, word)] {
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers) \
             VALUES ($1, gen_random_uuid(), $2, $3, $4, 'warn', 'warn') ON CONFLICT (actor) DO UPDATE SET \
             muted = excluded.muted, blocked = excluded.blocked, words = excluded.words",
        )
        .bind(READER)
        .bind(muted)
        .bind(blocked)
        .bind(words)
        .execute(&mut *conn)
        .await
        .unwrap();
        assert_eq!(window(&mut conn, 0).await, silent);
    }
    sqlx::query("DELETE FROM service.moderation_safety WHERE actor = $1")
        .bind(READER)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(window(&mut conn, 0).await, Some((1, true)));
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO service.public_post_cutoff(world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(window(&mut tx, 0).await, silent);
    tx.rollback().await.unwrap();
    let found: bool = sqlx::query_scalar(READ_SQL)
        .bind(READER)
        .bind(None::<&str>)
        .bind(true)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert!(found);
    assert_eq!(window(&mut conn, 0).await, silent);
}

async fn hours(conn: &mut PgConnection, zone: &str, start: &str, end: &str, level: &str) {
    sqlx::query(
        "UPDATE service.inbox_preferences SET time_zone = $2, quiet_start = $3, quiet_end = $4, watching = $5 \
         WHERE actor = $1",
    )
    .bind(READER)
    .bind(zone)
    .bind(start)
    .bind(end)
    .bind(level)
    .execute(conn)
    .await
    .unwrap();
}

/// A fixed offset opens the window early or closes it late at the DST change.
/// Even a muted feed must not advance its check during quiet hours.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn quiet_hours_use_the_readers_clock_and_invalid_settings_fail_closed() {
    let (pool, mut indexer) = setup().await;
    seed(&mut indexer).await;
    let mut conn = pool.acquire().await.unwrap();
    hours(&mut conn, "America/New_York", "22:00", "02:00", "all").await;
    for (clock, expected) in [
        ("01:59", Some((1, true))),
        ("02:00", None),
        ("05:30", None),
        ("06:30", None),
        ("07:00", Some((1, true))),
    ] {
        let at = format!("2025-11-02T{clock}:00Z").parse().unwrap();
        assert_eq!(window_at(&mut conn, 0, Some(at)).await, expected, "{clock}");
    }
    let at = "2025-11-02T10:00:00Z".parse().unwrap();
    for (zone, start, end) in [
        ("UTC", "09:00", "11:00"),
        ("Invalid/Zone", "13:00", "15:00"),
        ("UTC", "25:00", "27:00"),
    ] {
        hours(&mut conn, zone, start, end, "mute").await;
        assert_eq!(window_at(&mut conn, 0, Some(at)).await, None);
    }
    hours(&mut conn, "UTC", "09:00", "10:00", "mute").await;
    assert_eq!(window_at(&mut conn, 0, Some(at)).await, Some((1, false)));
}
