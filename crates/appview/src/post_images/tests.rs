use object_store::memory::InMemory;

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

const WORLD: &str = "did:web:world.example";
const AUTHOR: &str = "did:web:writer.example";
const READER: &str = "did:web:reader.example";
const KEY: &str = "3jzfcijpj2z2a";
const SCENE: &str = "room";
const TIME: &str = "2026-01-01T12:00:00Z";

/// One bad attachment must stop the entire post, not silently publish just the prose.
#[tokio::test]
async fn only_bounded_described_images_can_enter_the_outbox() {
    let good = json!({"alt":"Map", "jpeg":STANDARD.encode(jpeg::fixture(3, 5))});
    let four = json!(vec![&good; 4]);
    assert!(decode_uploads(&four).unwrap().unwrap().prepare().await.is_ok());
    for invalid in [
        Value::Null,
        json!([]),
        json!(vec![&good; 5]),
        json!([good, {"alt":" ", "jpeg":good["jpeg"]}]),
        json!([good, {"alt":"é".repeat(1_001), "jpeg":good["jpeg"]}]),
        json!([good, {"alt":"Map", "jpeg":"A".repeat(320_001)}]),
        json!([good, {"alt":"Map", "jpeg":good["jpeg"], "url":"https://elsewhere.invalid"}]),
    ] {
        assert!(decode_uploads(&invalid).is_err());
    }
    let disguised = json!([good, {"alt":"Map", "jpeg":STANDARD.encode(b"\xff\xd8<html>\xff\xd9")}]);
    assert!(decode_uploads(&disguised).unwrap().unwrap().prepare().await.is_err());
}

/// Persisting source bytes would leak metadata. Re-encoding on retry could change the pinned blob.
#[tokio::test]
async fn only_the_cleaned_bytes_can_be_retried_in_their_original_order() {
    let mut source = jpeg::fixture(15, 23);
    source.splice(2..2, [0xff, 0xfe, 0, 6, b'h', b'o', b'm', b'e']);
    let gallery = json!([
        {"alt":"First", "jpeg":STANDARD.encode(&source)},
        {"alt":"Second", "jpeg":STANDARD.encode(jpeg::fixture(23, 15))}
    ]);
    let prepared = decode_uploads(&gallery).unwrap().unwrap().prepare().await.unwrap();
    let mut job = json!({"record":{"images":prepared.images},"uploads":prepared.uploads});
    let first = pending(&job).unwrap().remove(0).into_bytes();
    assert!(!first.windows(4).any(|window| window == b"home"));
    let expected = atproto_dasl::cid::compute_raw_cid(&first).to_string();
    assert_eq!(job["record"]["images"][0]["image"]["ref"]["$link"], expected);
    assert_eq!(pending(&job).unwrap().remove(0).into_bytes(), first);
    job["uploads"].as_array_mut().unwrap().swap(0, 1);
    assert!(pending(&job).is_err());
    let uploads = job["uploads"].as_array_mut().unwrap();
    uploads.swap(0, 1);
    uploads.pop();
    assert!(pending(&job).is_err());
}

fn pin(did: &str, record: &Value) -> StrongRef {
    StrongRef {
        uri: format!("at://{did}/{}/{KEY}", record["$type"].as_str().unwrap()),
        cid: compute_cid_from_json(record).unwrap().to_string(),
        extra: Map::new(),
    }
}

fn post() -> Value {
    json!({
        "$type": Post::NSID, "world": WORLD, "scene": SCENE, "createdAt": TIME,
        "body": "We left at dawn.", "register": "in-character",
        "images":[{"alt":"A lighthouse", "image":jpeg::blob(&jpeg::fixture(8, 8))}]
    })
}

fn request(record: &Value) -> (GetPostImageInput, Value) {
    let post = pin(AUTHOR, record);
    let admission = json!({
        "$type": Admission::NSID, "post":post, "author":AUTHOR, "scene":SCENE,
        "place":{"epoch":1, "seq":1}, "createdAt": TIME, "authorityRev":1
    });
    let request = GetPostImageInput {
        actor: READER.into(),
        world: WORLD.into(),
        scene: SCENE.into(),
        index: 0,
        post,
        admission: pin(WORLD, &admission),
        extra: Map::new(),
    };
    (request, admission)
}

/// A different post version can name a different author host or reuse a once-visible image.
#[test]
fn a_blob_cannot_authorize_itself_or_change_the_selected_version() {
    let mut record = post();
    let (mut form, _) = request(&record);
    assert_eq!(owner(&form.post, Post::NSID), Some(AUTHOR));
    assert_eq!(owner(&form.admission, Admission::NSID), Some(WORLD));
    assert!(attachment(&record, &form).is_some());
    form.index = 1;
    assert!(attachment(&record, &form).is_none());
    form.index = 0;
    record["body"] = json!("Edited");
    assert!(attachment(&record, &form).is_none());
    record["images"][0]["image"]["mimeType"] = json!("text/html");
    assert!(attachment(&record, &request(&record).0).is_none());
    form.post.uri.push_str("?redirect=elsewhere");
    assert_eq!(owner(&form.post, Post::NSID), None);
}

fn create(did: &str, key: &str, rev: &str, record: Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        rev: rev.into(),
        collection: record["$type"].as_str().unwrap().into(),
        rkey: key.into(),
        action: Action::Create,
        cid: Some(compute_cid_from_json(&record).unwrap().to_string()),
        record: Some(record),
    })
}

/// Checking only the post CID would bypass a stale admission, a late mute on alt text, or a World cutoff.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn the_same_attachment_needs_a_visible_current_admission_at_release() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let record = post();
    let (form, admission) = request(&record);
    let scene = json!({"$type":"at.motet.pilot.scene", "title":"Pier", "state":"open", "cast":[AUTHOR],
        "openedBy":AUTHOR, "createdAt":TIME});
    indexer
        .ingest(&[
            create(WORLD, SCENE, "3l22222222222", scene),
            create(AUTHOR, KEY, "3l22222222223", record),
            create(WORLD, KEY, "3l22222222224", admission),
        ])
        .await
        .unwrap();
    let image = current(&pool, &form).await.unwrap();
    let mut stale = form.clone();
    stale.admission.cid.clone_from(&form.post.cid);
    assert_eq!(current(&pool, &stale).await.unwrap_err(), XrpcError::NotFound);
    sqlx::query(
        "INSERT INTO service.moderation_safety(actor,revision,blocked,muted,words,content,spoilers) \
         VALUES ($1,gen_random_uuid(),'{}','{}','{LIGHTHOUSE}','show','warn')",
    )
    .bind(READER)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(current(&pool, &form).await.unwrap_err(), XrpcError::NotFound);
    sqlx::query("UPDATE service.moderation_safety SET actor=$1, blocked=ARRAY[$2], words='{}' WHERE actor=$2")
        .bind(AUTHOR)
        .bind(READER)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(current(&pool, &form).await.unwrap_err(), XrpcError::NotFound);
    sqlx::query("DELETE FROM service.moderation_safety WHERE actor=$1")
        .bind(AUTHOR)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(current(&pool, &form).await.unwrap(), image);
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started,reads_restricted) VALUES ($1,'{}',true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(current(&pool, &form).await.unwrap_err(), XrpcError::NotFound);
}
