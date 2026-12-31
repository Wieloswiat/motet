use std::sync::Arc;

use atproto_record::tid::Tid;
use atproto_space::sync::SerializedRecord;
use motet_lexicons::at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE;
use motet_spaces::SpaceId;
use object_store::memory::InMemory;
use serde_json::json;
use zeroize::Zeroizing;

use super::*;
use crate::archive::{Archive, private::PrivateStore};
use crate::event::Event;
use crate::indexer::{AuthorRetentionBudget, Indexer, PrivateIngestScope};
use crate::private_spaces::snapshot::{VerifiedSceneRepo, verified_fixture};

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const AUTHOR: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const SCENE: &str = "3k5c5oqqa2222";
const FIRST: &str = "3k5c5oqqa2225";
const LATER: &str = "3k5c5oqqa2226";
const LAST: &str = "3k5c5oqqa2227";
const CREATED: &str = "2026-12-08T00:00:00Z";

fn audience() -> SpaceGeneration {
    SpaceGeneration {
        space: SpaceId {
            authority: WORLD.into(),
            kind: MEMBERS_SCENE.into(),
            key: SCENE.into(),
        },
        generation: 1,
    }
}

fn key(index: u64) -> String {
    Tid::from_parts(index, 0).encode()
}

fn post(index: u64, body: &str) -> SerializedRecord {
    SerializedRecord::encode(
        Post::NSID,
        key(index),
        &json!({"$type":Post::NSID, "world": WORLD,
        "scene": SCENE, "body": body, "register":"out-of-character", "createdAt":CREATED}),
    )
    .expect("encode private post")
}

async fn world(audience: &SpaceGeneration, rev: &str, posts: &[SerializedRecord]) -> VerifiedSceneRepo {
    world_with_cast(audience, rev, posts, &[AUTHOR], &[]).await
}

async fn world_with_cast(
    audience: &SpaceGeneration,
    rev: &str,
    posts: &[SerializedRecord],
    cast: &[&str],
    rolls: &[u8],
) -> VerifiedSceneRepo {
    let mut faces = rolls.iter();
    let mut records = vec![
        SerializedRecord::encode(
            Scene::NSID,
            SCENE,
            &json!({"$type":Scene::NSID,
        "title":"private title", "state":"open", "cast":cast, "openedBy":AUTHOR, "createdAt":CREATED}),
        )
        .expect("encode scene"),
    ];
    let space = audience.space.space_ref();
    for ((place, post), author) in (1_u64..).zip(posts).zip(cast.iter().cycle()) {
        let uri = format!("{space}/{author}/{}/{}", Post::NSID, post.rkey);
        let mut admission = json!({
            "$type": Admission::NSID, "post": {"uri": uri, "cid": post.cid.to_string()},
            "author": author, "scene": SCENE, "place": {"epoch":1, "seq":place},
            "authorityRev": 1, "createdAt": CREATED
        });
        if let Some(face) = faces.next() {
            admission["roll"] = json!({"count":1, "sides":6, "modifier":0, "faces":[face], "total":face});
        }
        records.push(SerializedRecord::encode(Admission::NSID, key(place), &admission).expect("encode admission"));
    }
    records.sort_by_cached_key(SerializedRecord::path);
    verified_fixture(audience, WORLD, rev, records).await
}

async fn writer(pool: &PgPool) -> Indexer {
    let store = PrivateStore::new(Arc::new(InMemory::new()), [3; 32], Zeroizing::new([2; 32]));
    let archive = Archive::new(Arc::new(InMemory::new()), "archive").with_private_store(Arc::new(store));
    Indexer::start(pool.clone(), &archive).await.expect("open test archive")
}

async fn ingest(
    writer: &mut Indexer,
    audience: &mut SpaceGeneration,
    snapshot: &VerifiedSceneRepo,
) -> AuthorCheckpoint {
    let seq = writer
        .ingest_private(PrivateIngestScope::new(audience, &snapshot.commit().repo), snapshot)
        .await
        .expect("append verified snapshot");
    AuthorCheckpoint {
        seq,
        head: SnapshotHead::verified(snapshot).expect("authenticated head"),
    }
}

/// The fifth author starts a new page. Rejecting that page outright or picking
/// only familiar authors would strand the fifth post behind the sixth.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_full_table_can_page_through_a_complete_round_in_order() {
    let pool = motet_testkit::services::database().await;
    let mut writer = writer(&pool).await;
    let mut audience = audience();
    let cast = [
        AUTHOR,
        "did:plc:cccccccccccccccccccccccc",
        "did:plc:dddddddddddddddddddddddd",
        "did:plc:eeeeeeeeeeeeeeeeeeeeeeee",
        "did:plc:ffffffffffffffffffffffff",
    ];
    let posts: Vec<_> = (1..=6).map(|index| post(index, "A reply")).collect();
    let snapshot = world_with_cast(&audience, FIRST, &posts, &cast, &[]).await;
    let observed = ingest(&mut writer, &mut audience, &snapshot).await;
    let page = |after| plan_refresh(&pool, &audience, observed.seq, &observed.head, after);
    let (plan, first) = page(None).await.unwrap();
    assert!(resolve_refresh(&pool, &plan).await.unwrap() == first);
    assert_eq!(first.next, Some(Place { epoch: 1, seq: 4 }));
    let (_, second) = page(first.next).await.unwrap();
    assert_eq!(second.next, None);
    let order: Vec<_> = first
        .places
        .iter()
        .chain(&second.places)
        .map(|entry| entry.place.seq)
        .collect();
    assert_eq!(order, [1, 2, 3, 4, 5, 6]);
}

/// A missing early pin may not disappear behind later decisions or a cursor.
/// Retention at a fixed author revision still changes the prepared view.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn refresh_keeps_unresolved_prefix_and_detects_same_head_retention() {
    let pool = motet_testkit::services::database().await;
    let mut writer = writer(&pool).await;
    let mut audience = audience();
    let posts: Vec<_> = (1..=18).map(|index| post(index, "initial passage")).collect();
    let [first, second, ..] = posts.as_slice() else {
        panic!("two fixture posts")
    };
    let world_first = world(&audience, FIRST, &posts).await;
    let checkpoint = ingest(&mut writer, &mut audience, &world_first).await;
    let older = verified_fixture(&audience, AUTHOR, FIRST, vec![second.clone()]).await;
    ingest(&mut writer, &mut audience, &older).await;
    let (plan, initial) = plan_refresh(&pool, &audience, checkpoint.seq, &checkpoint.head, None)
        .await
        .expect("prepare ordered page");
    assert_eq!(initial.next.map(|place| place.seq), Some(16));
    assert_eq!(initial.places.len(), 16);
    assert!(
        matches!(initial.places.first().map(|place| &place.state), Some(RefreshState::NeedsSnapshot(pin)) if pin.rkey == first.rkey)
    );
    assert!(
        matches!(initial.places.get(1).map(|place| &place.state), Some(RefreshState::NeedsRetention(pin)) if pin.rkey == second.rkey)
    );

    let observed = verified_fixture(&audience, AUTHOR, LATER, vec![first.clone(), second.clone()]).await;
    let author = ingest(&mut writer, &mut audience, &observed).await;
    let before = resolve_refresh(&pool, &plan)
        .await
        .expect("resolve previously missing pin");
    assert!(
        matches!(before.places.first().map(|place| &place.state), Some(RefreshState::NeedsRetention(pin)) if pin.rkey == first.rkey)
    );
    let retained = writer
        .retain_private_author(
            PrivateIngestScope::new(&mut audience, AUTHOR),
            &observed,
            &first.rkey,
            &first.cid.to_string(),
            &mut AuthorRetentionBudget::default(),
        )
        .await
        .expect("retain exact first pin");
    let after = resolve_refresh(&pool, &plan).await.expect("resolve retained pin");
    assert!(
        matches!(after.places.first().map(|place| &place.state), Some(RefreshState::Retained { author: head, retained_seq, .. }) if head == &author && retained_seq == &retained)
    );
    assert!(before != after);
    assert_eq!(after.next, initial.next);
    writer
        .ingest(&[Event::Identity {
            did: WORLD.into(),
            handle: Some("unrelated.example".into()),
        }])
        .await
        .expect("advance the unrelated global watermark");
    let checked = resolve_refresh_checked(&pool, &plan, &[(AUTHOR, &author)])
        .await
        .expect("pinned author head and scoped view are current");
    assert!(checked == after);
}

/// Authentic removal may preserve a text-free place, but an alternate version
/// must not change a prepared prefix's size or cursor silently.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn refresh_accepts_observed_removal_but_rejects_changed_prefix_or_world() {
    let pool = motet_testkit::services::database().await;
    let mut writer = writer(&pool).await;
    let mut audience = audience();
    let first = post(1, "admitted first");
    let second = post(2, "admitted second");
    let world_first = world(&audience, FIRST, &[first.clone(), second.clone()]).await;
    let checkpoint = ingest(&mut writer, &mut audience, &world_first).await;
    let observed = verified_fixture(&audience, AUTHOR, FIRST, vec![first, second.clone()]).await;
    let initial = ingest(&mut writer, &mut audience, &observed).await;
    let (plan, _) = plan_refresh(&pool, &audience, checkpoint.seq, &checkpoint.head, None)
        .await
        .expect("initial fixed prefix");
    let removed = verified_fixture(&audience, AUTHOR, LATER, vec![second.clone()]).await;
    let author = ingest(&mut writer, &mut audience, &removed).await;
    let current = resolve_refresh_checked(&pool, &plan, &[(AUTHOR, &author)])
        .await
        .expect("resolve witnessed removal using current author head");
    assert!(matches!(
        resolve_refresh_checked(&pool, &plan, &[(AUTHOR, &initial)]).await,
        Err(RefreshError::Stale)
    ));
    assert!(matches!(
        current.places.first().map(|place| &place.state),
        Some(RefreshState::Tombstone)
    ));

    let edited = verified_fixture(&audience, AUTHOR, LAST, vec![post(2, "alternate CID")]).await;
    ingest(&mut writer, &mut audience, &edited).await;
    assert!(matches!(resolve_refresh(&pool, &plan).await, Err(RefreshError::Stale)));
    check_refresh_world(&pool, &plan)
        .await
        .expect("only the author changed");
    let newer = world(&audience, LATER, &[second]).await;
    ingest(&mut writer, &mut audience, &newer).await;
    assert!(matches!(
        check_refresh_world(&pool, &plan).await,
        Err(RefreshError::Stale)
    ));
}

/// A second placement must not expose an already-retained post or a reroll,
/// even when the first placement lies before the requested cursor.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn refresh_suppresses_duplicate_retained_pin_across_cursor() {
    let pool = motet_testkit::services::database().await;
    let mut writer = writer(&pool).await;
    let mut audience = audience();
    let record = SerializedRecord::encode(
        Post::NSID,
        key(1),
        &json!({
            "$type":Post::NSID, "world": WORLD, "scene": SCENE, "body":"A challenge",
            "register":"out-of-character", "createdAt":CREATED, "roll":{"count":1,"sides":6,"modifier":0}
        }),
    )
    .expect("encode roll request");
    let first_world = world_with_cast(&audience, FIRST, std::slice::from_ref(&record), &[AUTHOR], &[2]).await;
    let initial = ingest(&mut writer, &mut audience, &first_world).await;
    let author = verified_fixture(&audience, AUTHOR, FIRST, vec![record.clone()]).await;
    ingest(&mut writer, &mut audience, &author).await;
    writer
        .retain_private_author(
            PrivateIngestScope::new(&mut audience, AUTHOR),
            &author,
            &record.rkey,
            &record.cid.to_string(),
            &mut AuthorRetentionBudget::default(),
        )
        .await
        .expect("retain unique admission");
    let (plan, page) = plan_refresh(&pool, &audience, initial.seq, &initial.head, None)
        .await
        .expect("read unique placement");
    let first = page.places.first().expect("unique retained body");
    assert!(matches!(first.state, RefreshState::Retained { .. }));

    let proofs = plan.proofs(&first_world).expect("World admission");
    assert_eq!(
        proofs
            .get(&first.place)
            .and_then(|proof| proof.roll.as_ref())
            .expect("requested roll")
            .faces,
        [2]
    );
    let duplicate = world_with_cast(&audience, LATER, &[record.clone(), record.clone()], &[AUTHOR], &[2, 6]).await;
    assert!(matches!(plan.proofs(&duplicate), Err(RefreshError::Stale)));
    let next = ingest(&mut writer, &mut audience, &duplicate).await;
    let (later, suppressed) = plan_refresh(&pool, &audience, next.seq, &next.head, Some(first.place))
        .await
        .expect("read after the first placement");
    assert_eq!(suppressed.places.len(), 0);
    assert_eq!(suppressed.next, None);
    assert!(later.proofs(&duplicate).expect("current World").is_empty());
    assert!(
        writer
            .retain_private_author(
                PrivateIngestScope::new(&mut audience, AUTHOR),
                &author,
                &record.rkey,
                &record.cid.to_string(),
                &mut AuthorRetentionBudget::default()
            )
            .await
            .is_err(),
        "the retention planner no longer considers the pin definite"
    );
}
