//! Reply intent at the boundary between the public projection and the durable send.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_appview::archive::Archive;
use motet_appview::event::{Action, Event, RecordEvent};
use motet_appview::indexer::Indexer;
use motet_appview::outbox::cutoff::{self, CloseResult};
use object_store::memory::InMemory;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{Fixture, OTHER_AUTHOR, OTHER_WORLD, SCENE, WORLD, cutoff_receipt, pause_at, reached};

const KEY: &str = "3jzfcijpj2z2a";
const POST: &str = "at.motet.pilot.post";

pub(super) fn record(did: &str, key: &str, rev: u32, value: Value) -> RecordEvent {
    RecordEvent {
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: value.get("$type").and_then(Value::as_str).expect("collection").into(),
        rkey: key.into(),
        action: Action::Create,
        cid: Some(
            atproto_dasl::compute_cid_from_json(&value)
                .expect("record CID")
                .to_string(),
        ),
        record: Some(value),
    }
}

fn admission(key: &str, rev: u32, scene: &str, pin: &Value, previous: Option<&Value>) -> Event {
    let mut value = json!({
        "$type":"at.motet.pilot.admission", "scene":scene, "author":OTHER_AUTHOR,
        "place":{"epoch":1,"seq":1}, "post":pin
    });
    if let Some(first) = previous {
        let cid = first.get("cid").expect("original post pin includes its CID");
        value
            .as_object_mut()
            .expect("admission record")
            .insert("replaces".into(), cid.clone());
    }
    Event::Record(record(WORLD, key, rev, value))
}

async fn targets(fixture: &Fixture, scene: &str) -> (Indexer, Value, Value) {
    let archive = Archive::new(Arc::new(InMemory::new()), "replies");
    let mut indexer = Indexer::start(fixture.pool.clone(), &archive).await.expect("indexer");
    let room = record(
        WORLD,
        scene,
        1,
        json!({"$type":"at.motet.pilot.scene","title":"Outside","state":"open"}),
    );
    let post = |rev, body: &str| {
        record(
            OTHER_AUTHOR,
            KEY,
            rev,
            json!({
                "$type":POST,"world":WORLD,"scene":scene,"body":body,"register":"in-character",
                "createdAt":"2026-10-26T00:00:00Z"
            }),
        )
    };
    let first = post(1, "Who goes there?");
    let mut edit = post(2, "Who is there?");
    edit.action = Action::Update;
    let original = json!({"uri":first.uri(),"cid":first.cid});
    let pending = json!({"uri":edit.uri(),"cid":edit.cid});
    indexer
        .ingest(&[
            Event::Record(room),
            Event::Record(first),
            admission(KEY, 2, scene, &original, None),
            Event::Record(edit),
        ])
        .await
        .expect("admission and unadmitted edit");
    (indexer, original, pending)
}

fn reply(target: &Value) -> Value {
    let mut input = Fixture::post_input(&Tid::new().to_string(), "A friend.", WORLD, SCENE);
    input
        .as_object_mut()
        .expect("post body")
        .insert("reply".into(), target.clone());
    input
}

async fn withdraw(indexer: &mut Indexer) {
    indexer
        .ingest(&[Event::Record(RecordEvent {
            did: OTHER_AUTHOR.into(),
            rev: "3l00000000003".into(),
            collection: POST.into(),
            rkey: KEY.into(),
            action: Action::Delete,
            cid: None,
            record: None,
        })])
        .await
        .expect("withdraw post");
}

/// A null or malformed target must not fall back to publishing a standalone post.
/// A valid pin from another scene does not belong in this one.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_a_public_target_in_the_same_scene_can_enter_the_outbox() {
    let fixture = Fixture::new(false).await;
    let (_, pin, _) = targets(&fixture, "elsewhere").await;
    let uri = &pin["uri"];
    let cid = &pin["cid"];
    for invalid in [
        Value::Null,
        json!([cid, uri]),
        json!({"uri":uri}),
        json!({"uri":uri,"cid":cid,"body":"injected"}),
        json!({"uri":uri,"cid":"invalid"}),
        json!({"uri":format!("at:space/{WORLD}/members/{KEY}"),"cid":cid}),
        json!({"uri":format!("at://{OTHER_AUTHOR}/at.motet.pilot.character/{KEY}"),"cid":cid}),
    ] {
        assert_eq!(
            fixture.create_post(&reply(&invalid)).await.0,
            StatusCode::BAD_REQUEST,
            "{invalid}"
        );
    }
    assert_eq!(fixture.create_post(&reply(&pin)).await.0, StatusCode::NOT_FOUND);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("outbox");
    assert_eq!(count, 0);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

/// An author edit is not an admission. Once admitted, the edit supersedes the
/// first version for new replies, never for a retry of one already published.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn replies_pin_the_admitted_version_and_survive_target_withdrawal() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let (mut indexer, first, edited) = targets(&fixture, SCENE).await;
    let mut elsewhere = reply(&first);
    elsewhere["world"] = json!(OTHER_WORLD);
    assert_eq!(fixture.create_post(&elsewhere).await.0, StatusCode::NOT_FOUND);
    assert_eq!(fixture.create_post(&reply(&edited)).await.0, StatusCode::NOT_FOUND);

    let mut input = reply(&first);
    let (status, admitted) = fixture.create_post(&input).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["status"], "admitted");
    let uri = admitted["uri"].as_str().expect("reply URI");
    assert_eq!(fixture.network.values.lock().expect("records")[uri]["reply"], first);

    indexer
        .ingest(&[admission("3jzfcijpj2z2b", 3, SCENE, &edited, Some(&first))])
        .await
        .expect("replace admission");
    assert_eq!(fixture.create_post(&reply(&first)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(fixture.create_post(&reply(&edited)).await.0, StatusCode::OK);
    withdraw(&mut indexer).await;
    assert_eq!(fixture.create_post(&reply(&edited)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(fixture.create_post(&input).await, (StatusCode::OK, admitted));
    input["reply"]["uri"] = json!(format!("at://{OTHER_AUTHOR}/{POST}/3jzfcijpj2z2b"));
    assert_eq!(fixture.create_post(&input).await.0, StatusCode::BAD_REQUEST);
    input["reply"] = edited;
    assert_eq!(fixture.create_post(&input).await.0, StatusCode::BAD_REQUEST);
    input.as_object_mut().expect("request").remove("reply");
    assert_eq!(fixture.create_post(&input).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
}

/// Closing prevents new replies even before the read cutoff. After it, a
/// distinct error for known targets would reveal which versions were admitted.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn closing_blocks_replies_and_restricted_history_cannot_be_probed() {
    let fixture = Fixture::new(false).await;
    let (_, admitted, pending) = targets(&fixture, SCENE).await;
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    assert_eq!(
        cutoff::close(&fixture.pool, &receipt).await.expect("close"),
        CloseResult::Closed
    );
    assert_eq!(fixture.create_post(&reply(&admitted)).await.0, StatusCode::CONFLICT);
    sqlx::query("UPDATE service.public_post_cutoff SET reads_restricted = true WHERE world = $1")
        .bind(WORLD)
        .execute(&fixture.pool)
        .await
        .expect("restrict reads");
    let known = fixture.create_post(&reply(&admitted)).await;
    assert_eq!(known.0, StatusCode::NOT_FOUND);
    assert_eq!(known, fixture.create_post(&reply(&pending)).await);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

/// A target may be withdrawn after enqueue. Trusting only the first check
/// would still send the reply to the PDS once the refreshed grant returns.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn withdrawing_a_target_during_refresh_stops_a_queued_reply() {
    let mut fixture = Fixture::new(false).await;
    fixture.expire_access_token().await;
    let (mut indexer, first, _) = targets(&fixture, SCENE).await;
    let (refreshing, release) = pause_at(&fixture.network.refresh_pause);
    let router = fixture.router.clone();
    let request = Fixture::create_request(&fixture.cookie, &reply(&first));
    let send = tokio::spawn(async move { router.oneshot(request).await.expect("response") });
    reached(refreshing).await;
    withdraw(&mut indexer).await;
    release.send(()).expect("return fresh grant");
    assert_eq!(send.await.expect("post handler").status(), StatusCode::NOT_FOUND);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}
