//! Service marks must survive a change of Inbox identity, not just a replay at the same version.

use std::sync::Arc;

use motet_appview::archive::Archive;
use motet_appview::event::{Action, Event, RecordEvent};
use motet_appview::indexer::Indexer;
use motet_appview::{MIGRATOR, projection};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::migrate::{MigrateError, Migrator};

const WORLD: &str = "did:plc:world";
const AUTHOR: &str = "did:plc:author";
const READER: &str = "did:plc:reader";
const OTHER: &str = "did:plc:other";
const POST: &str = "at.motet.pilot.post";
const ADMISSION: &str = "at.motet.pilot.admission";

async fn before_upgrade() -> PgPool {
    let pool = motet_testkit::services::database().await;
    Migrator::with_migrations(MIGRATOR.iter().filter(|m| m.version <= 21).cloned().collect())
        .run(&pool)
        .await
        .expect("last service schema before the Inbox identity change");
    pool
}

// Take only the raw public pins from the real indexer. Select the decisions
// to mark through the old views, never through today's admission logic.
async fn snapshot(pool: &PgPool) {
    let mut tx = pool.begin().await.expect("begin v12 snapshot transaction");
    sqlx::raw_sql(concat!(
        "DROP SCHEMA IF EXISTS v12 CASCADE; CREATE SCHEMA v12; SET LOCAL search_path = v12;",
        include_str!("fixtures/projection_v12.sql"),
        "INSERT INTO meta(version, archive_seq) SELECT 12, archive_seq FROM projection.meta;
         INSERT INTO records SELECT uri, did, collection, rkey, rev, cid, record FROM projection.records;
         INSERT INTO observed_versions SELECT uri, cid, rev, record, first_seq FROM projection.observed_versions;
         INSERT INTO version_deletions SELECT uri, max(rev) FROM projection.version_deletions GROUP BY uri;"
    ))
    .execute(&mut *tx)
    .await
    .expect("v12 snapshot");
    tx.commit().await.expect("commit v12 snapshot");
}

fn record(did: &str, rev: u32, key: &str, cid: &str, value: Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: value
            .get("$type")
            .and_then(Value::as_str)
            .expect("each fixture record names its collection")
            .into(),
        rkey: key.into(),
        action: Action::Create,
        cid: Some(cid.into()),
        record: Some(value),
    })
}

fn room(rev: u32) -> Event {
    record(
        WORLD,
        rev,
        "room",
        "scene",
        json!({"$type":"at.motet.pilot.scene", "state":"open", "title":"Room"}),
    )
}

fn post(key: &str, rev: u32, cid: &str) -> Event {
    record(
        AUTHOR,
        rev,
        key,
        cid,
        json!({"$type": POST, "world": WORLD, "scene":"room", "register":"in-character", "body": cid}),
    )
}

fn admit(key: &str, rev: u32, seq: u32, cid: &str, replaces: Option<&str>) -> Event {
    let mut value = json!({
        "$type": ADMISSION, "scene":"room", "author": AUTHOR, "place":{"epoch":1, "seq":seq},
        "post":{"uri":format!("at://{AUTHOR}/{POST}/{key}"), "cid":cid}
    });
    if let Some(previous) = replaces {
        value
            .as_object_mut()
            .expect("admission is a JSON object")
            .insert("replaces".into(), previous.into());
    }
    record(WORLD, rev, &format!("a{rev}"), &format!("admit-{rev}"), value)
}

async fn mark_v12(pool: &PgPool, actor: &str, place: i64, read: bool) {
    let changed: bool = sqlx::query_scalar(
        "WITH selected AS (
             SELECT encode(sha256(convert_to(
                 jsonb_build_array($1::text, admission_uri, admission_cid)::text, 'UTF8')), 'hex') AS id
             FROM v12.admitted_posts WHERE NOT withheld AND place_seq = $2
         ), marked AS (
             INSERT INTO service.inbox_reads SELECT $1, id FROM selected WHERE $3 RETURNING id
         ), unmarked AS (
             DELETE FROM service.inbox_reads
             WHERE actor = $1 AND id IN (SELECT id FROM selected) AND NOT $3 RETURNING id
         ) SELECT EXISTS (SELECT FROM marked UNION ALL SELECT FROM unmarked)",
    )
    .bind(actor)
    .bind(place)
    .bind(read)
    .fetch_one(pool)
    .await
    .expect("set the v12 read mark on the selected admission");
    assert!(changed, "v12 must change the selected decision's read state");
}

macro_rules! feed {
    () => {
        concat!(
            ", readable_admissions AS NOT MATERIALIZED ( \
                 SELECT v.* FROM projection.admitted_posts v WHERE NOT v.withheld",
            include_str!("../src/post_history/public_links.sql"),
            ") ",
            include_str!("../src/inbox/visible.sql"),
            ", readable_versions AS NOT MATERIALIZED ( \
                 SELECT v.uri, v.cid, v.record FROM projection.record_versions v WHERE true",
            include_str!("../src/post_history/public_links.sql"),
            ") ",
            include_str!("../src/inbox/feed.sql")
        )
    };
}

async fn marks(pool: &PgPool, actor: &str) -> Vec<(i64, bool)> {
    sqlx::query_as(concat!(
        "WITH seen AS (SELECT id FROM service.inbox_reads WHERE actor = $1)",
        feed!(),
        "SELECT place_seq, seen.id IS NOT NULL FROM events LEFT JOIN seen USING (id) ORDER BY place_seq"
    ))
    .bind(actor)
    .fetch_all(pool)
    .await
    .expect("read the upgraded Inbox in place order")
}

async fn watching_readers() -> (PgPool, Archive, Indexer) {
    let pool = before_upgrade().await;
    for reader in [READER, OTHER] {
        sqlx::query("INSERT INTO service.inbox_preferences(actor) VALUES ($1)")
            .bind(reader)
            .execute(&pool)
            .await
            .expect("create v12 Inbox preferences for each reader");
        sqlx::query(
            "INSERT INTO service.inbox_subscriptions(actor, world, scene, following) VALUES ($1, $2, '', true)",
        )
        .bind(reader)
        .bind(WORLD)
        .execute(&pool)
        .await
        .expect("subscribe each reader to the whole World");
    }
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let indexer = Indexer::start(pool.clone(), &archive)
        .await
        .expect("start the indexer on an empty archive");
    (pool, archive, indexer)
}

async fn legacy_database() -> (PgPool, Archive) {
    let (pool, archive, mut indexer) = watching_readers().await;
    indexer
        .ingest(&[
            room(1),
            post("p", 1, "A"),
            admit("p", 2, 1, "A", None),
            post("q", 2, "B"),
            admit("q", 3, 2, "B", None),
            post("r", 3, "C"),
            admit("r", 4, 3, "C", None),
            post("s", 4, "D"),
            admit("s", 5, 4, "D", None),
            post("t", 5, "Z"),
            admit("t", 6, 6, "Z", None),
        ])
        .await
        .expect("index the original admissions before readers mark them");
    snapshot(&pool).await;
    mark_v12(&pool, OTHER, 1, true).await;
    mark_v12(&pool, OTHER, 2, true).await;
    mark_v12(&pool, READER, 2, true).await;
    mark_v12(&pool, READER, 3, true).await;
    mark_v12(&pool, OTHER, 4, true).await;
    mark_v12(&pool, READER, 6, true).await;
    indexer
        .ingest(&[
            post("p", 6, "E"),
            admit("p", 7, 1, "E", Some("A")),
            post("q", 7, "F"),
            admit("q", 8, 2, "F", Some("B")),
            post("s", 8, "G"),
            admit("s", 9, 4, "G", Some("D")),
            admit("s", 10, 5, "G", None),
            Event::Record(RecordEvent {
                did: AUTHOR.into(),
                rev: "3l00000000009".into(),
                collection: POST.into(),
                rkey: "t".into(),
                action: Action::Delete,
                cid: None,
                record: None,
            }),
            record(
                WORLD,
                11,
                "close",
                "closed",
                json!({
                    "$type":"at.motet.pilot.closing", "scene":"room", "place":{"epoch":1, "seq":6},
                    "admission":{"uri":format!("at://{WORLD}/{ADMISSION}/a6"), "cid":"admit-6"},
                    "post":{"uri":format!("at://{AUTHOR}/{POST}/t"), "cid":"Z"}
                }),
            ),
            post("t", 10, "Z"),
            admit("t", 12, 7, "Z", None),
        ])
        .await
        .expect("index edits, a duplicate placement and a recreated post");
    snapshot(&pool).await;
    mark_v12(&pool, OTHER, 2, true).await;
    mark_v12(&pool, READER, 1, true).await;
    mark_v12(&pool, READER, 2, true).await;
    mark_v12(&pool, READER, 2, false).await;
    mark_v12(&pool, READER, 4, true).await;
    (pool, archive)
}

async fn upgrade(pool: &PgPool, archive: &Archive) {
    sqlx::raw_sql("DROP SCHEMA projection CASCADE; ALTER SCHEMA v12 RENAME TO projection;")
        .execute(pool)
        .await
        .expect("install the v12 projection before upgrading");
    MIGRATOR.run(pool).await.expect("migrate v12 Inbox marks");
    projection::ensure(pool, archive)
        .await
        .expect("upgrade the projection from the archive");
}

/// Keeping only the original mark would both lose a read after an edit and
/// forget an explicit unread. Copying by post address would cross placements.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn upgrade_keeps_each_readers_last_choice_at_the_same_place_exactly_once() {
    let (pool, archive) = legacy_database().await;
    upgrade(&pool, &archive).await;
    assert_eq!(
        marks(&pool, READER).await,
        [(1, true), (2, false), (3, true), (4, false), (5, false), (7, false)]
    );
    assert_eq!(
        marks(&pool, OTHER).await,
        [(1, false), (2, true), (3, false), (4, false), (5, false), (7, false)]
    );

    let selected: bool = sqlx::query_scalar(concat!(
        "WITH worlds AS (SELECT * FROM projection.worlds)",
        feed!(),
        include_str!("../src/inbox/checkpoint.sql"),
        include_str!("../src/inbox/read.sql")
    ))
    .bind(READER)
    .bind(None::<&str>)
    .bind(false)
    .fetch_one(&pool)
    .await
    .expect("mark the upgraded Inbox unread");
    assert!(selected);
    MIGRATOR
        .run(&pool)
        .await
        .expect("rerun service migrations after marking unread");
    projection::rebuild(&pool, &archive)
        .await
        .expect("replay the archive after marking unread");
    assert_eq!(
        marks(&pool, READER).await,
        [(1, false), (2, false), (3, false), (4, false), (5, false), (7, false)]
    );
}

/// A snapshot can redeliver several decisions under one World revision.
/// Dropping that chain loses a read and revives another player's stale mark.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn tied_revisions_keep_the_last_choice_on_the_edited_place() {
    let (pool, archive, mut indexer) = watching_readers().await;
    let mut first = admit("p", 2, 1, "A", None);
    let mut edit = admit("p", 3, 1, "B", Some("A"));
    indexer
        .ingest(&[room(1), post("p", 1, "A"), first.clone()])
        .await
        .unwrap();
    snapshot(&pool).await;
    mark_v12(&pool, READER, 1, true).await;
    indexer.ingest(&[post("p", 2, "B"), edit.clone()]).await.unwrap();
    snapshot(&pool).await;
    mark_v12(&pool, READER, 1, true).await;
    mark_v12(&pool, READER, 1, false).await;
    mark_v12(&pool, OTHER, 1, true).await;
    for event in [&mut first, &mut edit] {
        if let Event::Record(record) = event {
            record.rev = "3l00000000004".into();
        }
    }
    indexer.ingest(&[edit, first]).await.unwrap();
    drop(indexer);
    snapshot(&pool).await;
    upgrade(&pool, &archive).await;
    assert_eq!(marks(&pool, READER).await, [(1, false)]);
    assert_eq!(marks(&pool, OTHER).await, [(1, true)]);
}

/// Filtering out a hidden scene during migration would revive an old read
/// and lose a new one when the label clears. An edit that also changed the
/// date must still clear stale reads, but cannot transfer a new read.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn removing_a_scene_label_does_not_revive_superseded_reads() {
    let (pool, archive, mut indexer) = watching_readers().await;
    indexer
        .ingest(&[
            room(1),
            post("p", 1, "A"),
            admit("p", 2, 1, "A", None),
            post("q", 2, "B"),
            admit("q", 3, 2, "B", None),
        ])
        .await
        .expect("index both originals");
    snapshot(&pool).await;
    for place in [1, 2] {
        mark_v12(&pool, READER, place, true).await;
    }
    indexer
        .ingest(&[
            post("p", 3, "C"),
            admit("p", 4, 1, "C", Some("A")),
            record(
                AUTHOR,
                4,
                "q",
                "D",
                json!({
                    "$type": POST, "world": WORLD, "scene":"room", "register":"in-character",
                    "body":"D", "createdAt":"2026-12-30T00:00:00Z"
                }),
            ),
            admit("q", 5, 2, "D", Some("B")),
        ])
        .await
        .expect("index a prose edit and an edit that adds a date");
    snapshot(&pool).await;
    for place in [1, 2] {
        mark_v12(&pool, READER, place, true).await;
        mark_v12(&pool, READER, place, false).await;
        mark_v12(&pool, OTHER, place, true).await;
    }
    indexer
        .ingest(&[record(
            WORLD,
            6,
            "room",
            "hidden",
            json!({
                "$type":"at.motet.pilot.scene", "state":"open", "title":"Room",
                "labels":{"values":[{"val":"!hide"}]}
            }),
        )])
        .await
        .expect("hide the scene before migration");
    drop(indexer);
    snapshot(&pool).await;
    upgrade(&pool, &archive).await;
    assert_eq!(marks(&pool, OTHER).await, [] as [(i64, bool); 0]);

    let mut indexer = Indexer::start(pool.clone(), &archive)
        .await
        .expect("resume after migration");
    indexer.ingest(&[room(7)]).await.expect("remove the scene label");
    assert_eq!(marks(&pool, READER).await, [(1, false), (2, false)]);
    assert_eq!(marks(&pool, OTHER).await, [(1, true), (2, false)]);
}

/// Treating a service-only restore as a fresh install would permanently skip
/// the conversion and leave stale reads when the archive is replayed later.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn a_restore_with_marks_but_no_projection_must_not_consume_the_upgrade() {
    let pool = before_upgrade().await;
    sqlx::query("INSERT INTO service.inbox_reads VALUES ($1, repeat('a',64))")
        .bind(READER)
        .execute(&pool)
        .await
        .expect("restore a v12 read mark without a projection");
    assert!(matches!(
        MIGRATOR.run(&pool).await,
        Err(MigrateError::ExecuteMigration(sqlx::Error::Database(error), 24))
            if error.code().as_deref() == Some("P0001")
    ));
}
