use super::*;

use atproto_dasl::{cid::compute_raw_cid, compute_cid_from_json};
use atproto_record::tid::Tid;
use object_store::memory::InMemory;

use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;
use crate::projection;

const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const READER: &str = "did:web:reader.example";
const AUTHOR: &str = "did:web:author.example";
const POST: &str = Post::NSID;
const ADMISSION: &str = Admission::NSID;
const SCENE: &str = PublicScene::NSID;
const ROOM: &str = "study";

fn session() -> SessionRef {
    SessionRef::from_db(&[7; 32]).unwrap()
}

fn form() -> MemberHistoryInput {
    MemberHistoryInput {
        actor: READER.into(),
        world: WORLD.into(),
        scene: Some(ROOM.into()),
        cursor: None,
        extra: Map::new(),
    }
}

fn record(did: &str, collection: &str, key: &str, rev: u32, value: Value) -> RecordEvent {
    RecordEvent {
        did: did.into(),
        collection: collection.into(),
        rkey: key.into(),
        rev: Tid::from_parts(u64::from(rev), 0).encode(),
        action: Action::Create,
        cid: Some(compute_cid_from_json(&value).unwrap().to_string()),
        record: Some(value),
    }
}

fn room(rev: u32) -> RecordEvent {
    record(
        WORLD,
        SCENE,
        ROOM,
        rev,
        json!({
            "$type": SCENE, "title": "The study", "state": "closed", "cast": [AUTHOR], "openedBy": AUTHOR,
            "createdAt": "2026-01-01T00:00:00Z"
        }),
    )
}

fn post(seq: u32, rev: u32) -> RecordEvent {
    record(
        AUTHOR,
        POST,
        &Tid::from_parts(u64::from(seq), 0).encode(),
        rev,
        json!({
            "$type": POST, "world": WORLD, "scene": ROOM, "body": format!("Message {seq}"),
            "register": "out-of-character", "createdAt": "2026-01-02T00:00:00Z",
            "images": [{"alt": "Café", "image": {
                "$type": "blob", "ref": {"$link": compute_raw_cid(b"test").to_string()},
                "size": 4, "mimeType": "image/jpeg"
            }}], "unrelated": "Not for readers"
        }),
    )
}

async fn history(posts: u32) -> (PgPool, Indexer, Archive) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO service.oauth_sessions (id, sealed, expires_at) VALUES ($1, '', now() + interval '1 hour')",
    )
    .bind(session().as_bytes())
    .execute(&pool)
    .await
    .unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let mut events = vec![Event::Record(room(1))];
    for i in 1..=posts {
        let seq = i * 7;
        let p = post(seq, i);
        let admission = record(
            WORLD,
            ADMISSION,
            &p.rkey,
            i + 1,
            json!({
                "$type": ADMISSION, "scene": ROOM, "author": AUTHOR, "post": {"uri": p.uri(), "cid": p.cid},
                "place": {"epoch":1, "seq":seq}, "authorityRev":1, "createdAt":"2026-01-02T00:00:00Z"
            }),
        );
        events.extend([Event::Record(admission), Event::Record(p)]);
    }
    indexer.ingest(&events).await.unwrap();
    sqlx::query(
        "INSERT INTO service.public_post_cutoff
         (world, started, reads_restricted, converted, frozen_cid, frozen_records, frozen_revs)
         SELECT $1, '{}', true, true, 'frozen', jsonb_object_agg(uri,cid), jsonb_object_agg(uri,rev)
         FROM projection.records WHERE did = $1",
    )
    .bind(WORLD)
    .execute(&pool)
    .await
    .unwrap();
    (pool, indexer, archive)
}

/// Paging by count could skip a sparse place. Joining through today's post
/// instead of the admitted pin could expose an unreviewed edit or a recreation.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_last_admitted_text_survives_replay_and_never_a_withdrawal() {
    let (pool, mut indexer, archive) = history(17).await;
    let mut request = form();
    let mut edit = post(7, 18);
    let value = edit.record.as_mut().unwrap();
    value["body"] = json!("Unadmitted");
    edit.cid = Some(compute_cid_from_json(value).unwrap().to_string());
    edit.action = Action::Update;
    indexer.ingest(&[Event::Record(edit)]).await.unwrap();
    let (first, original) = stage(&pool, session(), &request).await.unwrap();
    assert_eq!(
        first.places[0],
        json!({
            "kind":"post", "place":{"epoch":1,"seq":7}, "author":AUTHOR,
            "register":"out-of-character", "body":"Message 7"
        })
    );
    request.cursor.clone_from(&first.cursor);
    let (last, _) = stage(&pool, session(), &request).await.unwrap();
    assert_eq!(last.places.len(), 1);
    assert_eq!(last.places[0]["place"]["seq"], 119);
    assert!(last.cursor.is_none());

    let deleted = RecordEvent {
        action: Action::Delete,
        record: None,
        cid: None,
        ..post(7, 19)
    };
    indexer
        .ingest(&[Event::Record(post(7, 20)), Event::Record(deleted)])
        .await
        .unwrap();
    assert!(
        original
            .recheck(&mut pool.acquire().await.unwrap(), session(), &first)
            .await
            .is_err()
    );
    projection::rebuild(&pool, &archive).await.unwrap();
    let (remaining, _) = stage(&pool, session(), &form()).await.unwrap();
    assert_eq!(remaining.places.len(), 16);
    assert_eq!(remaining.places[0]["place"]["seq"], 14);
    assert!(remaining.cursor.is_none());
}

/// Checking only reader settings misses an author's new block. Filtering
/// only visible strings misses muted descriptions and directly selected titles.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn either_side_can_hide_staged_text_and_unicode_mutes_cover_images_and_titles() {
    let (pool, _, _) = history(1).await;
    let request = form();
    let withheld = json!({"kind":"withheld","place":{"epoch":1,"seq":7}});
    let (page, checkpoint) = stage(&pool, session(), &request).await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    checkpoint.recheck(&mut conn, session(), &page).await.unwrap();
    sqlx::query("INSERT INTO service.moderation_safety VALUES($1,gen_random_uuid(),'{}',ARRAY[$2],'{}','hide','warn')")
        .bind(AUTHOR)
        .bind(READER)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(checkpoint.recheck(&mut conn, session(), &page).await.is_err());
    assert_eq!(
        stage(&pool, session(), &request).await.unwrap().0.places,
        std::slice::from_ref(&withheld)
    );
    sqlx::query("DELETE FROM service.moderation_safety WHERE actor = $1")
        .bind(AUTHOR)
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO service.moderation_safety VALUES($1,gen_random_uuid(),'{}','{}',ARRAY[$2],'hide','warn')")
        .bind(READER)
        .bind("CAFE\u{301}")
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(checkpoint.recheck(&mut conn, session(), &page).await.is_err());
    assert_eq!(stage(&pool, session(), &request).await.unwrap().0.places, [withheld]);
    sqlx::query("UPDATE service.moderation_safety SET words = ARRAY['STUDY'], revision = gen_random_uuid()")
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(stage(&pool, session(), &request).await.is_err());
    let list = MemberHistoryInput { scene: None, ..request };
    assert_eq!(
        stage(&pool, session(), &list).await.unwrap().0.scenes,
        [] as [super::Scene; 0]
    );
}

/// Pinning the reader but not the grant could release titles after a refresh
/// narrows access. A closing or reissued scene is not the frozen history either.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn neither_an_unfinished_change_nor_an_unfrozen_scene_can_offer_history() {
    let (pool, mut indexer, archive) = history(1).await;
    let list = MemberHistoryInput { scene: None, ..form() };
    let (page, checkpoint) = stage(&pool, session(), &list).await.unwrap();
    assert_eq!(page.scenes[0].title, "The study");
    assert_eq!(page.places, [] as [serde_json::Value; 0]);
    sqlx::query("UPDATE service.oauth_sessions SET generation = generation + 1")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        checkpoint
            .recheck(&mut pool.acquire().await.unwrap(), session(), &page)
            .await
            .is_err()
    );
    let (page, checkpoint) = stage(&pool, session(), &list).await.unwrap();
    sqlx::query("UPDATE service.public_post_cutoff SET converted = false")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        checkpoint
            .recheck(&mut pool.acquire().await.unwrap(), session(), &page)
            .await
            .is_err()
    );
    assert!(stage(&pool, session(), &list).await.is_err());
    sqlx::query("UPDATE service.public_post_cutoff SET converted = true")
        .execute(&pool)
        .await
        .unwrap();
    indexer.ingest(&[Event::Record(room(10))]).await.unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    assert!(stage(&pool, session(), &list).await.is_err());
    assert!(stage(&pool, session(), &form()).await.is_err());
}
