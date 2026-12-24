//! "Rebuild gives the same projections", from the first week.
//!
//! Records arrive interleaved across repositories and redelivered; the live
//! indexer applies them as they come. The projections must be what the
//! records' commit order implies, whatever the delivery, and rebuilding from
//! the archive alone must give exactly the same tables.

use std::collections::BTreeMap;
use std::sync::Arc;

use motet_appview::archive::Archive;
use motet_appview::event::{Action, Event, RecordEvent};
use motet_appview::indexer::{IndexError, Indexer};
use motet_appview::{MIGRATOR, projection};
use object_store::memory::InMemory;
use proptest::prelude::*;
use sqlx::PgPool;

const COLLECTION: &str = "at.motet.pilot.post";

/// One repository's operations in commit order, with increasing revisions.
fn repo(did: &'static str) -> impl Strategy<Value = Vec<Event>> {
    proptest::collection::vec((0..3u8, 0..4u8), 0..12).prop_map(move |ops| {
        ops.into_iter()
            .enumerate()
            .map(|(n, (rkey, action))| {
                let action = match action {
                    0 => Action::Delete,
                    1 => Action::Create,
                    _ => Action::Update,
                };
                let live = action != Action::Delete;
                Event::Record(RecordEvent {
                    did: did.into(),
                    rev: format!("3l{n:011}"),
                    collection: COLLECTION.into(),
                    rkey: format!("k{rkey}"),
                    action,
                    cid: live.then(|| format!("bafy-{did}-{n}")),
                    record: live.then(|| serde_json::json!({ "n": n })),
                })
            })
            .collect()
    })
}

fn streams() -> impl Strategy<Value = Vec<Vec<Event>>> {
    (repo("did:plc:alice"), repo("did:plc:bob"), repo("did:plc:carol")).prop_map(|(a, b, c)| vec![a, b, c])
}

/// What the records table must hold: each record as its newest operation
/// left it.
fn expected(streams: &[Vec<Event>]) -> Vec<(String, Option<String>)> {
    let mut latest = BTreeMap::new();
    for event in streams.iter().flatten() {
        if let Event::Record(r) = event {
            latest.insert(r.uri(), r.cid.clone());
        }
    }
    latest.into_iter().collect()
}

async fn records(pool: &PgPool) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT uri, cid FROM projection.records ORDER BY uri")
        .fetch_all(pool)
        .await
        .expect("records")
}

async fn versions(pool: &PgPool) -> Vec<(String, String, String, serde_json::Value)> {
    sqlx::query_as("SELECT uri, cid, rev, record FROM projection.record_versions ORDER BY uri, cid")
        .fetch_all(pool)
        .await
        .expect("versions")
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    #[ignore = "integration: needs PostgreSQL (devenv up)"]
    fn live_and_rebuilt_projections_match_commit_order(
        (streams, delivery) in streams().prop_flat_map(|s| (Just(s.clone()), motet_testkit::delivery::deliveries(s, 6))),
        batch in 1..6usize,
    ) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(async {
            let pool = motet_testkit::services::database().await;
            MIGRATOR.run(&pool).await.expect("migrations");
            let archive = Archive::new(Arc::new(InMemory::new()), "archive");

            let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("indexer");
            for chunk in delivery.chunks(batch) {
                indexer.ingest(chunk).await.expect("ingest");
            }
            let live = (records(&pool).await, versions(&pool).await);
            prop_assert_eq!(&live.0, &expected(&streams));

            projection::rebuild(&pool, &archive).await.expect("rebuild");
            prop_assert_eq!((records(&pool).await, versions(&pool).await), live);
            Ok(())
        })?;
    }
}

async fn admitted_positions(pool: &PgPool) -> Vec<(i64, i64)> {
    sqlx::query_as(
        "SELECT a.first_seq, p.first_seq FROM projection.admitted_posts m \
         JOIN projection.observed_versions a ON a.uri = m.admission_uri AND a.cid = m.admission_cid \
         JOIN projection.observed_versions p ON p.uri = m.post_uri AND p.cid = m.post_cid",
    )
    .fetch_all(pool)
    .await
    .expect("first archive positions for the admitted versions")
}

/// Redelivery and recreation must not turn old pins into new activity. Replacing
/// the first archive position with the latest revision's position would do so.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn admitted_pins_keep_their_first_archive_positions_across_rebuilds() {
    let pool = motet_testkit::services::database().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("indexer");
    let record = |did: &str, collection: &str, rev: u32, cid: &str, value| RecordEvent {
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: collection.into(),
        rkey: "room".into(),
        action: Action::Create,
        cid: Some(cid.into()),
        record: Some(value),
    };
    let world = "did:plc:world";
    let author = "did:plc:alice";
    let scene = record(world, "at.motet.pilot.scene", 1, "scene", serde_json::json!({}));
    let post = |rev| {
        record(
            author,
            COLLECTION,
            rev,
            "post",
            serde_json::json!({"world": world, "scene": "room"}),
        )
    };
    let post_uri = format!("at://{author}/{COLLECTION}/room");
    let admission = |rev| {
        record(
            world,
            "at.motet.pilot.admission",
            rev,
            "admission",
            serde_json::json!({
                "author": author, "scene": "room", "place": {"epoch": 0, "seq": 1},
                "post": {"uri": post_uri, "cid": "post"}
            }),
        )
    };
    indexer
        .ingest(&[Event::Record(scene), Event::Record(admission(2))])
        .await
        .expect("admission first");
    indexer.ingest(&[Event::Record(post(1))]).await.expect("post later");
    indexer
        .ingest(&[Event::Record(admission(2)), Event::Record(post(1))])
        .await
        .expect("redelivery");
    assert_eq!(admitted_positions(&pool).await, [(0, 1)]);

    let deletion = RecordEvent {
        action: Action::Delete,
        cid: None,
        record: None,
        ..post(2)
    };
    indexer
        .ingest(&[Event::Record(deletion), Event::Record(post(1))])
        .await
        .expect("stale redelivery after deletion");
    assert_eq!(admitted_positions(&pool).await, []);
    indexer
        .ingest(&[Event::Record(post(3)), Event::Record(admission(3))])
        .await
        .expect("same pins at later revisions");
    assert_eq!(admitted_positions(&pool).await, [(0, 1)]);

    projection::rebuild(&pool, &archive).await.expect("rebuild");
    assert_eq!(admitted_positions(&pool).await, [(0, 1)]);
}

/// An indexer that stopped after archiving but before applying catches up
/// on start, so projections never lag the archive for good.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn a_restart_applies_what_was_archived_but_not_applied() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let event = Event::Record(RecordEvent {
        did: "did:plc:alice".into(),
        rev: "3l00000000001".into(),
        collection: COLLECTION.into(),
        rkey: "k".into(),
        action: Action::Create,
        cid: Some("bafy".into()),
        record: Some(serde_json::json!({})),
    });
    drop(Indexer::start(pool.clone(), &archive).await.expect("first start"));
    // The crash window: durable in the archive, never applied.
    archive
        .writer()
        .await
        .expect("writer")
        .append(&[event])
        .await
        .expect("archived");

    Indexer::start(pool.clone(), &archive).await.expect("restart");
    assert_eq!(
        records(&pool).await,
        vec![(
            "at://did:plc:alice/at.motet.pilot.post/k".to_owned(),
            Some("bafy".to_owned())
        )]
    );
}

/// An unapplied durable segment cannot be skipped by a later successful batch.
/// Without poisoning, advancing the watermark would make restart lose that segment.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn fault_incomplete_batch_cannot_be_skipped_and_restart_replays_it() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let archive = Archive::new(motet_testkit::services::bucket(), "archive");
    let event = |key: &str, rev: u32| {
        Event::Record(RecordEvent {
            did: "did:plc:alice".into(),
            rev: format!("3l{rev:011}"),
            collection: COLLECTION.into(),
            rkey: key.into(),
            action: Action::Create,
            cid: Some(format!("cid-{key}")),
            record: Some(serde_json::json!({"text": key})),
        })
    };
    let first = event("first", 1);
    let interrupted = event("interrupted", 2);
    let later = event("later", 3);
    let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("start");
    let first_seq = indexer.ingest(std::slice::from_ref(&first)).await.expect("first batch");

    // The next archive append succeeds, but PostgreSQL rejects its projection.
    sqlx::query("ALTER TABLE projection.records ADD CONSTRAINT injected_failure CHECK (rkey <> 'interrupted')")
        .execute(&pool)
        .await
        .expect("inject transient database failure");
    assert!(matches!(
        indexer.ingest(std::slice::from_ref(&interrupted)).await,
        Err(IndexError::Projection(projection::ProjectionError::Db(_)))
    ));
    sqlx::query("ALTER TABLE projection.records DROP CONSTRAINT injected_failure")
        .execute(&pool)
        .await
        .expect("restore database");

    assert!(matches!(
        indexer.ingest(std::slice::from_ref(&later)).await,
        Err(IndexError::Poisoned)
    ));
    let applied: Option<i64> = sqlx::query_scalar("SELECT archive_seq FROM projection.meta")
        .fetch_one(&pool)
        .await
        .expect("watermark");
    assert_eq!(applied, Some(i64::try_from(first_seq).expect("sequence fits")));
    let archived = archive.read_from(0).await.expect("archive");
    assert_eq!(archived.len(), 2);
    assert_eq!(archived[0].1, vec![first]);
    assert_eq!(archived[1].1, vec![interrupted.clone()]);
    assert_eq!(
        records(&pool).await,
        vec![(
            "at://did:plc:alice/at.motet.pilot.post/first".to_owned(),
            Some("cid-first".to_owned())
        )]
    );

    drop(indexer);
    let mut restarted = Indexer::start(pool.clone(), &archive)
        .await
        .expect("restart catches up");
    assert_eq!(
        records(&pool).await,
        vec![
            (
                "at://did:plc:alice/at.motet.pilot.post/first".to_owned(),
                Some("cid-first".to_owned())
            ),
            (
                "at://did:plc:alice/at.motet.pilot.post/interrupted".to_owned(),
                Some("cid-interrupted".to_owned())
            )
        ]
    );
    restarted.ingest(&[later]).await.expect("new batch after catch-up");
    assert_eq!(
        records(&pool).await,
        vec![
            (
                "at://did:plc:alice/at.motet.pilot.post/first".to_owned(),
                Some("cid-first".to_owned())
            ),
            (
                "at://did:plc:alice/at.motet.pilot.post/interrupted".to_owned(),
                Some("cid-interrupted".to_owned())
            ),
            (
                "at://did:plc:alice/at.motet.pilot.post/later".to_owned(),
                Some("cid-later".to_owned())
            )
        ]
    );
}

/// An older SQL apply can't overwrite newer projected state or its archive
/// watermark, even if its archive writer previously owned that position.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL (devenv up)"]
async fn delayed_apply_cannot_regress_or_skip_the_public_archive_position() {
    let pool = motet_testkit::services::database().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "ordered");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.expect("indexer");
    let mut rival = Indexer::start(pool.clone(), &archive).await.expect("competing indexer");
    let identity = |handle: &str| Event::Identity {
        did: "did:plc:watermark".into(),
        handle: Some(handle.into()),
    };
    indexer
        .ingest(&[identity("first.example")])
        .await
        .expect("position zero");
    indexer
        .ingest(&[identity("second.example")])
        .await
        .expect("position one");
    assert!(matches!(
        rival.ingest(&[identity("rival.example")]).await,
        Err(IndexError::Archive(motet_appview::archive::ArchiveError::Fenced(0)))
    ));
    let mut db = pool.acquire().await.expect("projection connection");
    for incoming in [0, 1, 3] {
        let error = projection::apply(&mut db, projection::LIVE, incoming, &[identity("wrong.example")])
            .await
            .expect_err("stale, duplicate or skipped position");
        assert!(
            matches!(error, projection::ProjectionError::ArchiveOrder { previous: Some(1), incoming: got } if got == incoming)
        );
    }
    let state: (i64, String) =
        sqlx::query_as("SELECT archive_seq, handle FROM projection.meta CROSS JOIN projection.accounts")
            .fetch_one(&mut *db)
            .await
            .expect("live state");
    assert_eq!(state, (1, "second.example".into()));
    indexer
        .ingest(&[identity("third.example")])
        .await
        .expect("next real segment still applies");
    projection::rebuild(&pool, &archive)
        .await
        .expect("legacy V1 replay in order");
    let rebuilt: (i64, String) =
        sqlx::query_as("SELECT archive_seq, handle FROM projection.meta CROSS JOIN projection.accounts")
            .fetch_one(&mut *db)
            .await
            .expect("rebuilt state");
    assert_eq!(rebuilt, (2, "third.example".into()));
}
