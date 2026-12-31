//! An archive stops new public sends, not read-back or already accepted results.

use std::sync::atomic::Ordering;

use atproto_dasl::compute_cid_from_json;
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Fixture, OTHER_WORLD, WORLD, late_commit, pause_at, post_at_refresh, reached, wait_for_lock};

fn settings(config: &Value) -> Value {
    let profile = compute_cid_from_json(&json!({"displayName":"Harbour"})).expect("profile CID");
    let value = json!({"$type":"at.motet.pilot.worldConfig", "profileCid":profile.to_string(), "config":config});
    let cid = compute_cid_from_json(&value).expect("settings CID");
    json!({"uri":format!("at://{WORLD}/at.motet.pilot.worldConfig/self"), "cid":cid.to_string(), "value":value})
}

fn respond(fixture: &Fixture, status: StatusCode, body: Value) {
    *fixture.network.world_config.lock().expect("World config") = Some((status, body));
}

fn archive(fixture: &Fixture) {
    respond(fixture, StatusCode::OK, settings(&json!({"archived":true})));
}

/// The World is still open in Tap. An archive on the host must stop a save
/// without preventing the player from recovering the last copy.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn notebook_saves_observe_archive_before_the_projection_catches_up() {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::extract::Request;
    use axum::http::header;
    use motet_appview::archive::Archive;
    use motet_appview::event::{Action, Event, SpaceRecordEvent};
    use motet_appview::indexer::Indexer;
    use object_store::memory::InMemory;

    use super::{AUTHOR, ORIGIN, replies};

    let fixture = Fixture::new(false).await;
    let source = Archive::new(Arc::new(InMemory::new()), "notebook");
    let mut indexer = Indexer::start(fixture.pool.clone(), &source).await.unwrap();
    let space = format!("at:space/{WORLD}/group.opensocial.meta/self");
    let declaration = json!({"$type":"group.opensocial.declaration", "meta":space});
    let profile = json!({"$type":"group.opensocial.profile", "displayName":"Harbour", "joinPolicy":"invite"});
    indexer
        .ingest(&[
            Event::Record(replies::record(WORLD, "self", 1, declaration)),
            Event::SpaceRecord(SpaceRecordEvent {
                space,
                did: WORLD.into(),
                rev: "3l22222222222".into(),
                collection: "group.opensocial.profile".into(),
                rkey: "self".into(),
                action: Action::Create,
                cid: Some(compute_cid_from_json(&profile).unwrap().to_string()),
                record: Some(profile),
            }),
        ])
        .await
        .unwrap();
    let request = |body: &Value| {
        fixture.request_json(
            Request::post("/xrpc/at.motet.pilot.playerNotes")
                .header(header::ORIGIN, ORIGIN)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("__Host-motet_session={}", fixture.cookie))
                .header("x-motet-account", AUTHOR)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    };
    let mut save = json!({"actor":AUTHOR, "world":WORLD, "action":"save", "membersOnly":false,
        "revision":uuid::Uuid::nil(), "body":"The key is hidden."});
    let (status, saved) = request(&save).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    archive(&fixture);
    save["revision"] = json!(saved["revision"]);
    save["body"] = json!("Gone");
    assert_eq!(request(&save).await.0, StatusCode::NOT_FOUND);
    let (_, current) = request(&json!({"actor":AUTHOR, "world":WORLD, "action":"get"})).await;
    assert_eq!(current["body"], "The key is hidden.");
    assert_eq!(current["revision"], saved["revision"]);
}

/// A missing projection or a proxy error is not proof of a legacy World.
/// Even a well-formed record for another World must not let a draft into the queue.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn unverified_or_archived_settings_stop_enqueue_but_not_receipt_replay() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let mut other = settings(&json!({}));
    other["uri"] = json!(format!("at://{OTHER_WORLD}/at.motet.pilot.worldConfig/self"));
    let mut tampered = settings(&json!({"archived":true}));
    tampered["value"]["config"] = json!({});
    for (status, body) in [
        (StatusCode::NOT_FOUND, json!({"error":"RepoNotFound"})),
        (StatusCode::SERVICE_UNAVAILABLE, json!({"error":"RecordNotFound"})),
        (StatusCode::BAD_REQUEST, json!({"error":"RecordNotFound", "value":{}})),
        (StatusCode::OK, other),
        (StatusCode::OK, tampered),
        (StatusCode::OK, settings(&json!({"archived":null}))),
        (StatusCode::OK, settings(&json!({"archived":false}))),
        (StatusCode::OK, settings(&json!({"archived":"yes"}))),
        (StatusCode::OK, settings(&json!({"theme":{"preset":"unknown"}}))),
    ] {
        respond(&fixture, status, body);
        let (status, refusal) = fixture.post_with(&op, "Draft").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refusal["error"], "UpstreamFailure");
    }
    archive(&fixture);
    let (status, refusal) = fixture.post_with(&op, "Draft").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refusal["error"], "PublicPostingClosed");
    let queued: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM service.outbox)")
        .fetch_one(&fixture.pool)
        .await
        .expect("outbox");
    assert!(!queued);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);

    respond(&fixture, StatusCode::OK, settings(&json!({"rules":"Take turns."})));
    let accepted = fixture.post_with(&op, "Draft").await;
    assert_eq!(accepted.1["status"], "admitted");
    archive(&fixture);
    assert_eq!(fixture.post_with(&op, "Draft").await, accepted);
    assert_eq!(fixture.post_with(&op, "Changed").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(fixture.post().await.0, StatusCode::CONFLICT);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

/// An old proof cannot authorize a fresh create after the World archived
/// during token refresh. A never-sent post must not block other Worlds.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn archive_during_grant_refresh_cancels_the_unsent_post() {
    let mut fixture = Fixture::new(false).await;
    let (post, release) = post_at_refresh(&mut fixture).await;
    archive(&fixture);
    release.send(()).expect("grant after archive");
    let response = post.await.expect("post handler");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("response");
    let receipt: Value = serde_json::from_slice(&body).expect("unsent receipt");
    assert_eq!(receipt["error"], "PublicPostNotSent");
    let op: String = sqlx::query_scalar("SELECT op_id FROM service.outbox")
        .fetch_one(&fixture.pool)
        .await
        .expect("queued operation");
    respond(&fixture, StatusCode::OK, settings(&json!({})));
    assert_eq!(fixture.post_with(&op, "Hello").await, (StatusCode::CONFLICT, receipt));
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    fixture.network.visible.store(true, Ordering::SeqCst);
    let (_, next) = fixture
        .post_in_world(OTHER_WORLD, &Tid::new().to_string(), "Another World")
        .await;
    assert_eq!(next["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

/// A grant and cast checked before journaling can become stale while a
/// different transaction holds the queued post. No write has started yet.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn archive_while_the_worker_waits_to_record_dispatch_stops_the_send() {
    let mut fixture = Fixture::new(false).await;
    let (post, release) = post_at_refresh(&mut fixture).await;
    let mut lock = fixture.pool.begin().await.unwrap();
    sqlx::query("SELECT FROM service.outbox FOR UPDATE")
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    release.send(()).expect("fresh grant");
    wait_for_lock(&fixture.pool, "UPDATE service.outbox %").await;
    archive(&fixture);
    lock.rollback().await.unwrap();
    assert_eq!(post.await.unwrap().status(), StatusCode::CONFLICT);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

/// Waiting for the World after refresh must not extend an author's grant
/// past sign-out, even when both public records still permit posting.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn revocation_during_the_world_recheck_stops_the_prepared_send() {
    let mut fixture = Fixture::new(false).await;
    let (post, release) = post_at_refresh(&mut fixture).await;
    let (checking, finish) = pause_at(&fixture.network.scene_check_pause);
    release.send(()).expect("fresh grant");
    reached(checking).await;
    fixture.store.revoke(&fixture.cookie).await.expect("sign out");
    finish.send(()).expect("public scene");
    assert_eq!(post.await.expect("post handler").status(), StatusCode::UNAUTHORIZED);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
}

/// A read-back miss during archive is not permission to resend, or proof
/// that the first attempt failed. A late commit still has a public URI and CID.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn archive_preserves_uncertain_publication_until_read_back() {
    let fixture = Fixture::new(true).await;
    let op = Tid::new().to_string();
    assert_eq!(fixture.post_with(&op, "Late").await.0, StatusCode::BAD_GATEWAY);
    archive(&fixture);
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    let reads = fixture.network.reads.load(Ordering::SeqCst);
    sqlx::query("UPDATE service.outbox SET next_attempt_at = clock_timestamp()")
        .execute(&fixture.pool)
        .await
        .expect("retry the ambiguous create");
    assert_eq!(fixture.post_with(&op, "Late").await.0, StatusCode::BAD_GATEWAY);
    assert!(fixture.network.reads.load(Ordering::SeqCst) > reads);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);

    let (uri, cid) = late_commit(&fixture, &op).await;
    fixture
        .network
        .tenor_faults
        .lock()
        .expect("archived tenor")
        .push_back(StatusCode::FORBIDDEN);
    let (status, answer) = fixture.post_with(&op, "Late").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["uri"], uri);
    assert_eq!(answer["cid"], cid);
    assert_eq!(answer["status"], "refused");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}
