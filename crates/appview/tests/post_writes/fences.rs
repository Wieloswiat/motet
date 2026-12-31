//! Public sends can outlive the account, the scene and the owner's confirmation.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use atproto_record::tid::Tid;
use axum::http::StatusCode;
use motet_appview::api;
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::SessionRef;
use motet_appview::outbox::{
    self,
    cutoff::{self, CloseResult},
};
use motet_xrpc::Caller;
use serde_json::json;

use super::{
    AUTHOR, Fixture, OTHER_WORLD, OWNER, WORLD, cutoff_receipt, edit_fixture, edit_post, late_commit, make_due,
    pause_at, reached, wait_for_lock,
};

/// The tenor may already be closing even while its reply is lost. A worker
/// looking only at the start receipt could resend or block the next World.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn pending_start_allows_only_read_back_without_blocking_another_world() {
    let fixture = Fixture::new(true).await;
    let op = Tid::new().to_string();
    let uncertain = fixture.post_with(&op, "Late").await;
    assert_eq!(uncertain.0, StatusCode::BAD_GATEWAY);
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    sqlx::query("UPDATE service.public_post_cutoff SET pending_start = $2 WHERE world = $1")
        .bind(WORLD)
        .bind(json!({"actor":OWNER,"op":receipt.op,"revision":"A".repeat(43)}))
        .execute(&fixture.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE service.outbox SET paused = true WHERE op_id = $1")
        .bind(&op)
        .execute(&fixture.pool)
        .await
        .unwrap();
    fixture.network.fail_pds.store(false, Ordering::SeqCst);
    fixture.network.visible.store(true, Ordering::SeqCst);
    let reads = fixture.network.reads.load(Ordering::SeqCst);
    make_due(&fixture, &op).await;
    assert_eq!(fixture.post_with(&op, "Late").await, uncertain);
    assert!(fixture.network.reads.load(Ordering::SeqCst) > reads);
    assert_eq!(fixture.post().await.0, StatusCode::CONFLICT);
    let (_, next) = fixture
        .post_in_world(OTHER_WORLD, &Tid::new().to_string(), "Next")
        .await;
    assert_eq!(next["status"], "admitted");
    let (uri, cid) = late_commit(&fixture, &op).await;
    let (_, result) = fixture.post_with(&op, "Late").await;
    assert_eq!(result["status"], "failed");
    assert_eq!(result["uri"], uri);
    assert_eq!(result["cid"], cid);
    let other = cutoff_receipt(&fixture, WORLD).await;
    assert_eq!(
        cutoff::close(&fixture.pool, &other).await.unwrap(),
        CloseResult::Conflict
    );
    assert_eq!(
        cutoff::close(&fixture.pool, &receipt).await.unwrap(),
        CloseResult::Closed
    );
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
    let submissions = fixture.network.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 1);
    assert_eq!(submissions[0]["world"], OTHER_WORLD);
}

/// A plain retry must not recover a place or CID that the status endpoint
/// now withholds. Merely checking for a cutoff during the request is too late.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn restricting_history_also_hides_a_plain_post_receipt() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let (_, post) = fixture.post_with(&op, "Hello").await;
    assert_eq!(post["status"], "admitted");
    let uri = post["uri"].as_str().unwrap();
    let receipt = cutoff_receipt(&fixture, WORLD).await;
    cutoff::close(&fixture.pool, &receipt).await.unwrap();
    assert_eq!(fixture.post_with(&op, "Hello").await.1, post);
    sqlx::query("UPDATE service.public_post_cutoff SET reads_restricted = true WHERE world = $1")
        .bind(WORLD)
        .execute(&fixture.pool)
        .await
        .unwrap();
    let hidden = fixture.status(uri).await;
    assert_eq!(hidden.0, StatusCode::NOT_FOUND);
    assert_eq!(fixture.post_with(&op, "Hello").await, hidden);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

async fn restrict_history(fixture: &Fixture, world: &str) {
    let receipt = cutoff_receipt(fixture, world).await;
    assert_eq!(
        cutoff::close(&fixture.pool, &receipt)
            .await
            .expect("close the World at its last public admission"),
        CloseResult::Closed
    );
    sqlx::query(
        "WITH changed AS (UPDATE service.public_read_epoch SET epoch = epoch + 1)
         UPDATE service.public_post_cutoff SET reads_restricted = true WHERE world = $1",
    )
    .bind(world)
    .execute(&fixture.pool)
    .await
    .expect("restrict the closed World and advance the read epoch");
}

/// Only one of two concurrent requests published before the World closed.
/// Treating a matching insert as new would distinguish the hidden receipt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_first_send_is_uncertain_when_the_world_hides_its_history() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let (checking, resume) = pause_at(&fixture.network.scene_check_pause);
    let send = async {
        reached(checking).await;
        let (issuing, release) = pause_at(&fixture.network.service_token_pause);
        let restrict = async {
            reached(issuing).await;
            // Hold the winner's row so the duplicate reaches INSERT while
            // the gate is open. Close waits for that insertion to finish.
            let mut lock = fixture.pool.begin().await.unwrap();
            sqlx::query("SELECT FROM service.outbox FOR UPDATE")
                .fetch_one(&mut *lock)
                .await
                .unwrap();
            resume.send(()).unwrap();
            wait_for_lock(&fixture.pool, "INSERT INTO service.outbox %").await;
            lock.rollback().await.unwrap();
            restrict_history(&fixture, WORLD).await;
            release.send(()).unwrap();
        };
        let (result, ()) = tokio::join!(fixture.post_with(&op, "Hello"), restrict);
        result
    };
    let (duplicate, (status, reply)) = tokio::join!(fixture.post_with(&op, "Hello"), send);
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(reply.get("cid").is_none());
    assert!(!reply.to_string().contains(&op));
    let hidden = fixture.status(&format!("at://{AUTHOR}/at.motet.pilot.post/{op}")).await;
    assert_eq!(hidden.0, StatusCode::NOT_FOUND);
    assert_eq!(duplicate, hidden);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
}

/// A conversion in another World cannot make a successful post uncertain.
/// Comparing global epochs instead of checking this World would lose the place.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn another_world_hiding_its_history_does_not_hide_an_admission() {
    let mut fixture = Fixture::new(false).await;
    fixture.router = api::served_router(
        Arc::new(api::State {
            pool: fixture.pool.clone(),
            auth: Arc::clone(&fixture.auth),
            client: Arc::clone(&fixture.client),
        }),
        fixture
            .auth
            .authenticate(Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) }))),
        motet_xrpc::limits::Limits::new(4, 1, Duration::from_secs(30), None),
        None,
        "/unused".into(),
        None,
        Arc::new(motet_appview::moderation::Moderators::new("").expect("no report reviewers")),
    )
    .expect("served AppView router");
    fixture.network.visible.store(true, Ordering::SeqCst);
    let (issuing, release) = pause_at(&fixture.network.service_token_pause);
    let restrict = async {
        reached(issuing).await;
        restrict_history(&fixture, OTHER_WORLD).await;
        release.send(()).unwrap();
    };
    let ((status, post), ()) = tokio::join!(fixture.post(), restrict);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(post["status"], "admitted");
}

/// A conversion can roll back after a sign-out. Checking the session before
/// waiting for the cutoff would release the admission to the old tab.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn signing_out_while_the_edit_receipt_waits_requires_the_exact_retry() {
    let (mut fixture, edit, _) = edit_fixture().await;
    let mut lock = fixture.pool.begin().await.unwrap();
    sqlx::query("SELECT FROM service.public_read_epoch FOR UPDATE")
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    let sign_out = async {
        wait_for_lock(&fixture.pool, "SELECT epoch FROM service.public_read_epoch FOR SHARE").await;
        tokio::time::timeout(Duration::from_secs(5), fixture.store.revoke(&fixture.cookie))
            .await
            .expect("sign-out must not wait behind the receipt")
            .unwrap();
        let fresh = fixture.fresh_author_session().await;
        lock.rollback().await.unwrap();
        fresh
    };
    let ((status, reply), fresh) = tokio::join!(edit_post(&fixture, &edit, AUTHOR), sign_out);
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(reply.get("cid").is_none());
    assert!(!reply.to_string().contains(AUTHOR));
    fixture.cookie = fresh;
    let (_, admitted) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(admitted["status"], "admitted");
    assert_eq!(admitted["uri"], edit["post"]["uri"]);
    assert_ne!(admitted["cid"], edit["post"]["cid"]);
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.network.submissions.lock().unwrap().len(), 2);
}

/// A token arriving after sign-out cannot authorize a submission. Reusing the
/// queued session ID alone would spend it and release the receipt to a stale tab.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn signing_out_during_token_issuance_pauses_the_original_admission() {
    let mut fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let (issuing, release) = pause_at(&fixture.network.service_token_pause);
    let revoke = async {
        reached(issuing).await;
        fixture.store.revoke(&fixture.cookie).await.unwrap();
        release.send(()).unwrap();
    };
    let ((status, _), ()) = tokio::join!(fixture.post_with(&op, "Hello"), revoke);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(fixture.network.submissions.lock().unwrap().is_empty());
    fixture.cookie = fixture.fresh_author_session().await;
    let fresh = SessionRef::from_cookie(&fixture.cookie).unwrap();
    outbox::resume_account(&fixture.pool, AUTHOR, &fresh).await.unwrap();
    assert_eq!(fixture.post_with(&op, "Hello").await.1["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    let submissions = fixture.network.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 1);
    assert_eq!(submissions[0]["op"], op);
}

/// A token may be issued while the session is live but replaced while the
/// worker waits for the job lock. Only the replacement can authorize admission.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn renewing_during_the_dispatch_wait_discards_the_issued_token() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let (issuing, release) = pause_at(&fixture.network.service_token_pause);
    let renew = async {
        reached(issuing).await;
        let mut lock = fixture.pool.begin().await.unwrap();
        sqlx::query("SELECT FROM service.outbox FOR UPDATE")
            .fetch_one(&mut *lock)
            .await
            .unwrap();
        release.send(()).unwrap();
        wait_for_lock(&fixture.pool, "SELECT lease_until FROM service.outbox %").await;
        let current = fixture
            .store
            .get_session::<Grant>(&fixture.cookie)
            .await
            .unwrap()
            .unwrap();
        fixture
            .store
            .refresh(&fixture.cookie, current.generation, |mut grant: Grant| async move {
                grant.access_token = "fresh".into();
                Ok::<_, ()>(grant)
            })
            .await
            .unwrap()
            .expect("renew the same session");
        lock.rollback().await.unwrap();
    };
    let ((_, outcome), ()) = tokio::join!(fixture.post_with(&op, "Hello"), renew);
    assert_eq!(outcome["status"], "pending");
    assert!(fixture.network.submissions.lock().unwrap().is_empty());
    let fresh = SessionRef::from_cookie(&fixture.cookie).unwrap();
    outbox::resume_account(&fixture.pool, AUTHOR, &fresh).await.unwrap();
    assert_eq!(fixture.post_with(&op, "Hello").await.1["status"], "admitted");
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.network.submissions.lock().unwrap().len(), 1);
}

/// A successful HTTP status without a CID proves neither the pin nor a
/// failure. Retrying the write on a read miss could recreate a deleted post.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn malformed_success_requires_the_original_record_without_another_send() {
    let fixture = Fixture::new(false).await;
    fixture.network.visible.store(true, Ordering::SeqCst);
    fixture.network.omit_pds_cid.store(true, Ordering::SeqCst);
    fixture.network.lag_pds_reads.store(true, Ordering::SeqCst);
    let op = Tid::new().to_string();
    let uncertain = fixture.post_with(&op, "Later").await;
    assert_eq!(uncertain.0, StatusCode::BAD_GATEWAY);
    make_due(&fixture, &op).await;
    assert_eq!(fixture.post_with(&op, "Later").await, uncertain);
    assert!(fixture.network.submissions.lock().unwrap().is_empty());
    fixture.network.lag_pds_reads.store(false, Ordering::SeqCst);
    make_due(&fixture, &op).await;
    let (_, result) = fixture.post_with(&op, "Later").await;
    assert_eq!(result["status"], "admitted");
    assert_eq!(result["uri"], format!("at://{AUTHOR}/at.motet.pilot.post/{op}"));
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.network.submissions.lock().unwrap().len(), 1);
}
