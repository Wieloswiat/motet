use std::sync::atomic::{AtomicUsize, Ordering};

use object_store::memory::InMemory;

use super::*;
use crate::archive::Archive;
use crate::auth::accounts::tests::setup;
use crate::event::Event;
use crate::inbox::daily_tests::{WORLD, seed};
use crate::indexer::Indexer;

const READER: &str = "did:web:reader.example";
const ADDRESS: &str = "reader@example.test";

struct LostResponse {
    pool: PgPool,
    attempts: AtomicUsize,
}

#[async_trait::async_trait]
impl Mailer for LostResponse {
    async fn verify(&self, _: &str, _: &str) -> Result<(), ()> {
        panic!("a reminder must not request verification")
    }

    async fn remind(&self, address: &str) -> Result<(), ()> {
        assert_eq!(address, ADDRESS);
        // Observe through another connection. An SMTP call inside the claim
        // transaction would leave the previous window visible here.
        let consumed: bool = sqlx::query_scalar(
            "SELECT e.after_seq = m.archive_seq FROM service.inbox_email e CROSS JOIN projection.meta m \
             WHERE e.actor = $1",
        )
        .bind(READER)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        assert!(consumed);
        self.attempts.fetch_add(1, Ordering::Relaxed);
        Err(())
    }
}

fn sealed(server: &Server, revision: Uuid, actor: &str, code: Option<&str>) -> Vec<u8> {
    let contact = Contact {
        actor: actor.to_owned(),
        address: ADDRESS.to_owned(),
        code: code.map(str::to_owned),
    };
    server.store.seal_contact(revision, &contact).unwrap()
}

async fn due_reader() -> (Arc<Server>, LostResponse, Indexer) {
    let server = setup().await;
    let pool = &server.pool;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    seed(&mut indexer).await;
    sqlx::query("INSERT INTO service.inbox_preferences(actor) VALUES ($1)")
        .bind(READER)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO service.inbox_subscriptions(actor, world, scene, following) VALUES ($1, $2, '', true)")
        .bind(READER)
        .bind(WORLD)
        .execute(pool)
        .await
        .unwrap();
    let revision = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO service.inbox_email(actor, revision, sealed, verified, after_seq, next_check) \
         VALUES ($1, $2, $3, true, 0, clock_timestamp())",
    )
    .bind(READER)
    .bind(revision)
    .bind(sealed(&server, revision, READER, None))
    .execute(pool)
    .await
    .unwrap();
    let mail = LostResponse {
        pool: pool.clone(),
        attempts: AtomicUsize::new(0),
    };
    (server, mail, indexer)
}

async fn make_due(pool: &PgPool) {
    sqlx::query("UPDATE service.inbox_email SET next_check = clock_timestamp() WHERE actor = $1")
        .bind(READER)
        .execute(pool)
        .await
        .unwrap();
}

/// A relay timeout may follow acceptance. Retrying, or leaving a post eligible
/// on the next day, would send another reminder for the same unread post.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn concurrent_workers_spend_the_daily_attempt_even_on_a_lost_response() {
    let (server, mail, _) = due_reader().await;
    let before: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    tokio::try_join!(one(&server, &mail), one(&server, &mail)).unwrap();
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 1);
    let next: DateTime<Utc> = sqlx::query_scalar("SELECT next_check FROM service.inbox_email WHERE actor = $1")
        .bind(READER)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(next >= before + chrono::Duration::hours(24));
    make_due(&server.pool).await;
    one(&server, &mail).await.unwrap();
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 1);
    let mut conn = server.pool.acquire().await.unwrap();
    let window = daily_window(&mut conn, READER, 0, None).await.unwrap().unwrap();
    assert!(window.unread_id.is_some(), "a reminder must not mark the post read");
}

/// Advancing while quiet loses the reminder. Failing to advance for a muted
/// post sends it retroactively when the reader unmutes the World.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn quiet_hours_defer_posts_but_unmuting_does_not_resurrect_them() {
    for quiet in [true, false] {
        let (server, mail, _) = due_reader().await;
        let pool = &server.pool;
        let check = reserve(pool).await.unwrap().unwrap();
        let preference = if quiet {
            "UPDATE service.inbox_preferences SET \
             quiet_start = to_char(statement_timestamp() AT TIME ZONE 'UTC' - interval '1 hour', 'HH24:MI'), \
             quiet_end = to_char(statement_timestamp() AT TIME ZONE 'UTC' + interval '1 hour', 'HH24:MI')"
        } else {
            "UPDATE service.inbox_preferences SET watching = 'mute'"
        };
        sqlx::query(preference).execute(pool).await.unwrap();
        dispatch(&server, &mail, &check).await.unwrap();
        assert_eq!(mail.attempts.load(Ordering::Relaxed), 0);
        assert!(reserve(pool).await.unwrap().is_none());
        sqlx::query("UPDATE service.inbox_preferences SET quiet_start = NULL, quiet_end = NULL, watching = 'all'")
            .execute(pool)
            .await
            .unwrap();
        make_due(pool).await;
        one(&server, &mail).await.unwrap();
        assert_eq!(mail.attempts.load(Ordering::Relaxed), usize::from(quiet));
    }
}

/// A ranking started just before bedtime must not spend the reminder after
/// quiet hours begin. Reusing the ranking timestamp would authorize delivery.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn quiet_hours_are_checked_again_when_claiming() {
    let (server, _, _) = due_reader().await;
    let check = reserve(&server.pool).await.unwrap().unwrap();
    let mut conn = server.pool.acquire().await.unwrap();
    sqlx::query("UPDATE service.inbox_preferences SET quiet_start = '22:00', quiet_end = '08:00'")
        .execute(&mut *conn)
        .await
        .unwrap();
    let at = |clock: &str| Some(format!("2025-01-01T{clock}Z").parse().unwrap());
    let window = daily_window(&mut conn, READER, 0, at("21:59:59"))
        .await
        .unwrap()
        .unwrap();
    assert!(window.unread_id.is_some());
    let contact = consume(&mut conn, &server.store, &check, &window, at("22:00:00"))
        .await
        .unwrap();
    assert!(contact.is_none());
    let after = "2025-01-02T08:00:00Z".parse().unwrap();
    let contact = consume(&mut conn, &server.store, &check, &window, Some(after))
        .await
        .unwrap();
    assert!(contact.is_some(), "the quiet check must not consume the window");
}

/// Checking only post authors or only checking the reader before ranking lets
/// a deactivated watcher receive mail. Reactivation must not replay old posts.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn an_inactive_watcher_consumes_activity_silently() {
    let (server, mail, mut indexer) = due_reader().await;
    let check = reserve(&server.pool).await.unwrap().unwrap();
    let mut conn = server.pool.acquire().await.unwrap();
    let window = daily_window(&mut conn, READER, 0, None).await.unwrap().unwrap();
    assert!(window.unread_id.is_some());
    let account = |active| Event::Account {
        did: READER.into(),
        active,
        status: None,
    };
    indexer.ingest(&[account(false)]).await.unwrap();
    let silent = daily_window(&mut conn, READER, 0, None).await.unwrap().unwrap();
    assert!(silent.unread_id.is_none());
    let contact = consume(&mut conn, &server.store, &check, &window, None).await.unwrap();
    assert!(contact.is_none());
    drop(conn);
    indexer.ingest(&[account(true)]).await.unwrap();
    make_due(&server.pool).await;
    one(&server, &mail).await.unwrap();
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 0);
}

/// Changes during ranking cannot authorize mail for a now-read, muted or blocked post,
/// even if the enrollment and the public archive have not changed.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn changes_to_the_readers_inbox_invalidate_the_ranked_candidate() {
    let (server, _, _) = due_reader().await;
    let check = reserve(&server.pool).await.unwrap().unwrap();
    let mut conn = server.pool.acquire().await.unwrap();
    let window = daily_window(&mut conn, READER, 0, None).await.unwrap().unwrap();
    let id = window.unread_id.as_ref().unwrap();
    for change in [
        sqlx::query("UPDATE service.inbox_preferences SET watching = 'mute' WHERE actor = $1").bind(READER),
        sqlx::query("DELETE FROM service.inbox_subscriptions WHERE actor = $1").bind(READER),
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers)
             VALUES ($1, gen_random_uuid(), '{}', '{}', '{arrival}', 'warn', 'warn')",
        )
        .bind(READER),
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers)
             VALUES ('did:plc:author', gen_random_uuid(), '{}', ARRAY[$1], '{}', 'warn', 'warn')",
        )
        .bind(READER),
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers)
             VALUES ($1, gen_random_uuid(), '{}', ARRAY[$2], '{}', 'warn', 'warn')",
        )
        .bind(WORLD)
        .bind(READER),
        sqlx::query("INSERT INTO service.public_post_cutoff(world, started, reads_restricted) VALUES ($1, '{}', true)")
            .bind(WORLD),
        sqlx::query("INSERT INTO service.inbox_reads(actor, id) VALUES ($1, $2)")
            .bind(READER)
            .bind(id),
    ] {
        let mut tx = server.pool.begin().await.unwrap();
        change.execute(&mut *tx).await.unwrap();
        let contact = consume(&mut tx, &server.store, &check, &window, None).await.unwrap();
        assert!(contact.is_none());
        tx.rollback().await.unwrap();
    }
    let contact = consume(&mut conn, &server.store, &check, &window, None).await.unwrap();
    assert!(contact.is_some());
}

/// Looking up consent by actor alone could use a new enrollment to send
/// a reminder reserved under a previous, removed one.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_reservation_cannot_outlive_its_enrollment() {
    let (server, mail, _) = due_reader().await;
    let check = reserve(&server.pool).await.unwrap().unwrap();
    let replacement = Uuid::now_v7();
    sqlx::query("UPDATE service.inbox_email SET revision = $1, sealed = $2 WHERE actor = $3")
        .bind(replacement)
        .bind(sealed(&server, replacement, READER, None))
        .bind(READER)
        .execute(&server.pool)
        .await
        .unwrap();
    dispatch(&server, &mail, &check).await.unwrap();
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 0);
    make_due(&server.pool).await;
    one(&server, &mail).await.unwrap();
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 1);
}

/// Trusting the mutable verified flag alone could send to a pending address
/// or a different actor, despite the authenticated contents of the contact.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_readers_sealed_verified_contact_can_receive_a_reminder() {
    let (server, mail, _) = due_reader().await;
    let check = reserve(&server.pool).await.unwrap().unwrap();
    for (actor, code) in [("did:web:other.example", None), (READER, Some("00000000"))] {
        sqlx::query("UPDATE service.inbox_email SET sealed = $1 WHERE actor = $2")
            .bind(sealed(&server, check.revision, actor, code))
            .bind(READER)
            .execute(&server.pool)
            .await
            .unwrap();
        assert!(dispatch(&server, &mail, &check).await.is_err());
    }
    assert_eq!(mail.attempts.load(Ordering::Relaxed), 0);
}

/// Clearing a whole bucket when one attempt expires would let a requester
/// bypass the rolling limit. Live pending verifications must survive too.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cleanup_preserves_unexpired_codes_and_recent_attempts_in_the_same_bucket() {
    let server = setup().await;
    let pool = &server.pool;
    let expired = Uuid::now_v7();
    let pending = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO service.inbox_email(actor, revision, sealed, verified, expires_at) VALUES \
         ('expired', $1, $2, false, clock_timestamp() - interval '1 minute'), \
         ('pending', $3, $4, false, clock_timestamp() + interval '10 minutes')",
    )
    .bind(expired)
    .bind(sealed(&server, expired, "expired", Some("12345678")))
    .bind(pending)
    .bind(sealed(&server, pending, "pending", Some("87654321")))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO service.inbox_email_limits(bucket, requested_at) VALUES \
         ($1, clock_timestamp() - interval '61 minutes'), ($1, clock_timestamp() - interval '30 minutes')",
    )
    .bind(server.store.contact_bucket("actor", READER))
    .execute(pool)
    .await
    .unwrap();
    expire(pool).await.unwrap();
    let remaining: Vec<String> = sqlx::query_scalar("SELECT actor FROM service.inbox_email")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(remaining, ["pending"]);
    let attempts: Vec<bool> = sqlx::query_scalar(
        "SELECT requested_at > statement_timestamp() - interval '1 hour' FROM service.inbox_email_limits",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(attempts, [true]);
}
