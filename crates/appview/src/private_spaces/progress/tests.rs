use chrono::{Duration, Utc};
use serde_json::json;

use super::super::reader_tests::{fixture_audience, long_scene};
use super::*;
use crate::archive::private::SnapshotHead;
use crate::projection::private_scene::plan_refresh;

const ALICE: &str = "did:web:alice.example";
const SCENE: &str = "at:space/did:web:world.example/at.motet.pilot.space.membersScene/3k5c5oqqa2222";

async fn login(store: &SessionStore) -> SessionRef {
    let cookie = store
        .create_session(&json!({"did": ALICE}), Utc::now() + Duration::hours(1))
        .await
        .unwrap();
    SessionRef::from_cookie(&cookie).unwrap()
}

// Exercise the commit fence after the live grant and authority observations.
// This row is never used to open a scene or authorize a request.
async fn choice(pool: &PgPool, session: SessionRef) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO service.members_scene_continuations (session_id, id, expires_at, purpose, status, sealed)
         VALUES ($1, $2, clock_timestamp() + INTERVAL '1 hour', 'read', 'ready', ''::bytea)
         ON CONFLICT (session_id) DO UPDATE SET id = EXCLUDED.id",
    )
    .bind(session.as_bytes())
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Advancing to a place the World never admitted could hide future posts.
/// Neither a later admission nor an empty page confirms the requested place.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_an_exact_admission_can_advance_a_bookmark() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let audience = fixture_audience();
    drop(long_scene(&pool, &audience).await);
    let (archive_seq, rev, digest): (i64, String, Vec<u8>) =
        sqlx::query_as("SELECT archive_seq, rev, digest FROM projection.private_heads WHERE repo = $1")
            .bind(&audience.space.authority)
            .fetch_one(&pool)
            .await
            .unwrap();
    let head = SnapshotHead {
        rev,
        digest: digest.try_into().unwrap(),
    };
    let world_seq = u64::try_from(archive_seq).unwrap();
    let store = SessionStore::new(pool.clone(), [4; 32]);
    let session = login(&store).await;
    let id = choice(&pool, session).await;
    let mark = async |seq| {
        let progress = Progress {
            id,
            actor: ALICE,
            mark: Some(Place { epoch: 1, seq }),
            store: &store,
        };
        let (_, page) = plan_refresh(&pool, &audience, world_seq, &head, progress.after())
            .await
            .unwrap();
        progress.prepare(&pool, &session, &audience, &page).await
    };
    for missing in [0, MAX_PLAY_SEQUENCE] {
        assert!(matches!(
            mark(missing).await,
            Err(SceneReadError::Reader(ReaderError::NotFound))
        ));
    }
    let (_, change) = mark(1).await.unwrap();
    let advance = change.expect("the first admission can still advance the bookmark");
    advance
        .commit(pool.begin().await.unwrap(), &store, session)
        .await
        .unwrap();
    let key = store.progress_id(ALICE, &audience.space.space_ref(), audience.generation);
    assert_eq!(
        load(&pool, &store, &session, &key).await.unwrap().1,
        Some(Place { epoch: 1, seq: 1 })
    );
}

/// A delayed device must not undo progress from a new recovery epoch, even
/// when two initial marks race or the browser changes scenes before commit.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_late_mark_cannot_rewind_another_session_or_follow_a_new_choice() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [4; 32]);
    let one = login(&store).await;
    let two = login(&store).await;
    let key = store.progress_id(ALICE, SCENE, 9);
    let (grant_generation, current) = load(&pool, &store, &one, &key).await.unwrap();
    assert_eq!(current, None);
    let early = Advance {
        id: choice(&pool, one).await,
        key,
        place: Place { epoch: 1, seq: 90 },
        grant_generation,
    };
    let later = Advance {
        id: choice(&pool, two).await,
        key,
        place: Place { epoch: 2, seq: 0 },
        grant_generation,
    };
    let (older, newer) = tokio::join!(
        early.commit(pool.begin().await.unwrap(), &store, one),
        later.commit(pool.begin().await.unwrap(), &store, two),
    );
    newer.unwrap();
    assert!(older.is_ok() || older == Err(unavailable()));
    assert_eq!(load(&pool, &store, &one, &key).await.unwrap().1, Some(later.place));
    later.commit(pool.begin().await.unwrap(), &store, two).await.unwrap();
    assert_eq!(
        early.commit(pool.begin().await.unwrap(), &store, one).await,
        Err(unavailable())
    );
    let next = Advance {
        place: Place { epoch: 2, seq: 1 },
        ..later
    };
    choice(&pool, two).await;
    assert!(matches!(
        next.commit(pool.begin().await.unwrap(), &store, two).await,
        Err(XrpcError::NotFound)
    ));
    assert_eq!(load(&pool, &store, &two, &key).await.unwrap().1, Some(later.place));
    let accepted = Advance { id: early.id, ..next };
    accepted.commit(pool.begin().await.unwrap(), &store, one).await.unwrap();
    assert_eq!(load(&pool, &store, &two, &key).await.unwrap().1, Some(accepted.place));
}

/// A copied ciphertext must not become a bookmark for another reader, scene
/// or incarnation, or stand in for a directory cursor if the seal loses its purpose.
#[tokio::test]
async fn a_saved_position_cannot_move_across_readers_or_scene_incarnations() {
    let pool = PgPool::connect_lazy("postgres://localhost").unwrap();
    let store = SessionStore::new(pool, [5; 32]);
    let key = store.progress_id(ALICE, SCENE, 1);
    let place = Place { epoch: 1, seq: 43 };
    let cursor = store.seal_directory(&key, &place).unwrap();
    assert!(store.open_progress(&key, cursor).is_err());
    let mark = store.seal_progress(&key, place).unwrap();
    assert!(store.open_directory::<Place>(&key, mark).is_err());
    for other in [
        store.progress_id("did:web:bob.example", SCENE, 1),
        store.progress_id(ALICE, &format!("{SCENE}3"), 1),
        store.progress_id(ALICE, SCENE, 2),
    ] {
        let sealed = store.seal_progress(&key, place).unwrap();
        assert!(store.open_progress(&other, sealed).is_err());
    }
}
