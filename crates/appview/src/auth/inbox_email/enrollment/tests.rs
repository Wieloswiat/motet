use std::sync::Arc;

use object_store::memory::InMemory;

use super::*;
use crate::archive::Archive;
use crate::auth::{accounts::tests::setup, inbox_email::Mailer};
use crate::event::Event;
use crate::indexer::Indexer;

const ALICE: &str = "did:web:alice.example";
const BOB: &str = "did:web:bob.example";
const ADDRESS: &str = "Alice.Reader+inbox@mail.example.test";

struct NoDelivery;

#[async_trait::async_trait]
impl Mailer for NoDelivery {
    async fn verify(&self, _: &str, _: &str) -> Result<(), ()> {
        panic!("must not send before commit")
    }

    async fn remind(&self, _: &str) -> Result<(), ()> {
        panic!("enrollment must not send reminders")
    }
}

async fn enabled() -> Server {
    let mut server = Arc::try_unwrap(setup().await).unwrap();
    server.mail = Some(Arc::new(NoDelivery));
    server
}

async fn call(server: &Server, actor: &str, command: Command) -> Result<Outcome, StatusCode> {
    let mut tx = server.pool.begin().await.unwrap();
    let result = apply(server, &mut tx, actor, command).await;
    if !matches!(result, Err(error) if error.is_server_error()) {
        tx.commit().await.unwrap();
    }
    result
}

fn send_to(address: &str) -> Command {
    Command::Request {
        address: address.into(),
    }
}

async fn pending(server: &Server) -> (Uuid, String) {
    let outcome = call(server, ALICE, send_to(ADDRESS)).await.unwrap();
    let mut delivery = outcome.verification.unwrap();
    (outcome.revision.unwrap(), delivery.code.take().unwrap())
}

/// A mailbox parser accepting display names, extra recipients or control
/// characters could send to a different address than the one rate-limited.
#[test]
fn only_one_bounded_bare_mailbox_can_request_a_code() {
    assert!(valid_address(ADDRESS));
    for address in [
        "name <a@x.test>",
        "a@x.test, b@y.test",
        "a@x.test\r\nBcc: b@y.test",
        "a@x.test\n",
        " a@x.test",
        "a@x.test ",
        "a@localhost",
        "a@[127.0.0.1]",
        "a@127.0.0.1",
        "a@-x.test",
        "a@x-.test",
        "a@x..test",
        "é@x.test",
        "a@é.test",
        "\"a\"@x.test",
        ".a@x.test",
        "a.@x.test",
        "a..b@x.test",
    ] {
        assert!(!valid_address(address));
    }
    let label = "x".repeat(63);
    assert!(!valid_address(&format!("{label}xx@x.test")));
    assert!(!valid_address(&format!("a@{label}x.test")));
    assert!(!valid_address(&format!("a@{label}.{label}.{label}.{label}")));
}

/// A stale cancel must not disable verified consent. Starting the window at
/// request time would notify the player about posts from before they opted in.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_confirmation_starts_the_daily_window_and_rotates_authority() {
    let mut server = enabled().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(server.pool.clone(), &archive).await.unwrap();
    let (revision, code) = pending(&server).await;
    assert!(code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit()));
    let status = call(&server, ALICE, Command::Status {}).await.unwrap();
    assert_eq!(status.state, "pending");
    assert!(status.verification.is_none());
    assert_eq!(status.hint.as_deref(), Some("A***@m***"));
    assert_eq!(
        call(&server, ALICE, send_to(ADDRESS)).await.err(),
        Some(StatusCode::CONFLICT)
    );
    let event = [Event::Identity {
        did: BOB.into(),
        handle: None,
    }];
    indexer.ingest(&event).await.unwrap();
    let latest = indexer.ingest(&event).await.unwrap();
    let first_check: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT clock_timestamp() + interval '24 hours'")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    let daily = call(&server, ALICE, Command::Verify { revision, code }).await.unwrap();
    assert_eq!(daily.state, "daily");
    assert!(daily.verification.is_none());
    let (after, delayed, sealed): (i64, bool, Vec<u8>) =
        sqlx::query_as("SELECT after_seq, next_check >= $1, sealed FROM service.inbox_email WHERE actor = $2")
            .bind(first_check)
            .bind(ALICE)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(after, i64::try_from(latest).unwrap());
    assert!(delayed);
    let current = daily.revision.unwrap();
    assert!(server.store.open_contact(current, sealed).unwrap().code.is_none());
    assert_eq!(
        call(&server, ALICE, Command::Remove { revision }).await.err(),
        Some(StatusCode::CONFLICT)
    );
    server.mail = None;
    let status = call(&server, ALICE, Command::Status {}).await.unwrap();
    assert_eq!(status.revision, Some(current));
    let removed = call(&server, ALICE, Command::Remove { revision: current })
        .await
        .unwrap();
    assert_eq!(removed.state, "unavailable");
    assert!(removed.hint.is_none());
    assert_eq!(call(&server, ALICE, send_to(ADDRESS)).await.err(), Some(UNAVAILABLE));
}

/// Treating a missing row like an empty projection would accept consent without
/// a baseline. Treating the empty projection as zero would skip the first batch.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_an_initialized_empty_archive_starts_before_batch_zero() {
    let server = enabled().await;
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    crate::projection::ensure(&server.pool, &archive).await.unwrap();
    let (revision, code) = pending(&server).await;
    let daily = call(&server, ALICE, Command::Verify { revision, code }).await.unwrap();
    let after: i64 = sqlx::query_scalar("SELECT after_seq FROM service.inbox_email WHERE actor = $1")
        .bind(ALICE)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(after, -1);

    let revision = daily.revision.unwrap();
    call(&server, ALICE, Command::Remove { revision }).await.unwrap();
    let (revision, code) = pending(&server).await;
    sqlx::query("DELETE FROM projection.meta")
        .execute(&server.pool)
        .await
        .unwrap();
    assert!(call(&server, ALICE, Command::Verify { revision, code }).await.is_err());
    let status = call(&server, ALICE, Command::Status {}).await.unwrap();
    assert_eq!(status.state, "pending");
    assert_eq!(status.revision, Some(revision));
}

/// Parsing failures must not spare guesses, and deleting an exhausted or
/// expired request must never let a delayed tab confirm its replacement.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn expiry_and_guess_limits_survive_new_transactions() {
    let mut server = enabled().await;
    let (revision, code) = pending(&server).await;
    sqlx::query("UPDATE service.inbox_email SET expires_at = clock_timestamp() - interval '1 second'")
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(
        call(&server, ALICE, Command::Verify { revision, code }).await.err(),
        Some(StatusCode::CONFLICT)
    );
    let (next, code) = pending(&server).await;
    let guess = |revision, code: &str| Command::Verify {
        revision,
        code: code.into(),
    };
    assert_eq!(
        call(&server, ALICE, guess(revision, &code)).await.err(),
        Some(StatusCode::CONFLICT)
    );
    server.mail = None;
    assert_eq!(call(&server, ALICE, guess(next, &code)).await.err(), Some(UNAVAILABLE));
    server.mail = Some(Arc::new(NoDelivery));
    for wrong in ["", "0000000", "123456789", "0123456!"] {
        assert_eq!(
            call(&server, ALICE, guess(next, wrong)).await.err(),
            Some(StatusCode::BAD_REQUEST)
        );
    }
    let wrong = if code == "00000000" { "11111111" } else { "00000000" };
    assert_eq!(
        call(&server, ALICE, guess(next, wrong)).await.err(),
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    assert_eq!(
        call(&server, ALICE, guess(next, &code)).await.err(),
        Some(StatusCode::CONFLICT)
    );
    pending(&server).await;
}

/// Moving a sealed contact to another actor or changing only the database
/// status must not reveal a hint or report consent.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn sealed_consent_must_match_the_actor_and_state() {
    let server = enabled().await;
    let (revision, _) = pending(&server).await;
    sqlx::query("UPDATE service.inbox_email SET actor = $1")
        .bind(BOB)
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(call(&server, BOB, Command::Status {}).await.err(), Some(UNAVAILABLE));
    assert_eq!(
        call(&server, BOB, Command::Remove { revision }).await.err(),
        Some(UNAVAILABLE)
    );
    sqlx::query(
        "UPDATE service.inbox_email SET actor = $1, verified = true, expires_at = NULL, \
         after_seq = 0, next_check = now()",
    )
    .bind(ALICE)
    .execute(&server.pool)
    .await
    .unwrap();
    let status = call(&server, ALICE, Command::Status {}).await.unwrap();
    assert_eq!(status.state, "reset");
    assert!(status.hint.is_none());
    assert!(status.verification.is_none());
}

/// After a key change, a fresh Settings page needs the revision to remove the
/// unreadable contact. A delayed reset must not delete its replacement.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn unreadable_contact_can_only_be_removed_by_its_current_revision() {
    let mut server = enabled().await;
    let (revision, code) = pending(&server).await;
    server.store = SessionStore::new(server.pool.clone(), [9; 32]);
    assert_eq!(
        call(&server, ALICE, Command::Verify { revision, code }).await.err(),
        Some(UNAVAILABLE)
    );
    assert_eq!(call(&server, ALICE, send_to(ADDRESS)).await.err(), Some(UNAVAILABLE));
    let mail = server.mail.take();
    let reset = call(&server, ALICE, Command::Status {}).await.unwrap();
    assert_eq!(reset.state, "reset");
    assert_eq!(reset.revision, Some(revision));
    assert!(reset.hint.is_none());
    assert!(reset.verification.is_none());
    let removed = call(&server, ALICE, Command::Remove { revision }).await.unwrap();
    assert_eq!(removed.state, "unavailable");

    server.mail = mail;
    let (next, _) = pending(&server).await;
    assert_eq!(
        call(&server, ALICE, Command::Remove { revision }).await.err(),
        Some(StatusCode::CONFLICT)
    );
    assert_eq!(
        call(&server, ALICE, Command::Status {}).await.unwrap().revision,
        Some(next)
    );
}

/// Removing a request, changing case or switching actors must not reset the
/// limits. Expiring one attempt must free one slot, not the whole hour.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cancellations_preserve_actor_and_address_limits_independently() {
    let server = enabled().await;
    for attempt in 0..3 {
        let (revision, _) = pending(&server).await;
        call(&server, ALICE, Command::Remove { revision }).await.unwrap();
        if attempt == 0 {
            sqlx::query(
                "UPDATE service.inbox_email_limits SET requested_at = clock_timestamp() - interval '30 minutes'",
            )
            .execute(&server.pool)
            .await
            .unwrap();
        }
    }
    let limited = Some(StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(call(&server, ALICE, send_to("other@x.test")).await.err(), limited);
    assert_eq!(
        call(&server, BOB, send_to(&ADDRESS.to_ascii_lowercase())).await.err(),
        limited
    );
    sqlx::query("UPDATE service.inbox_email_limits SET requested_at = requested_at - interval '31 minutes'")
        .execute(&server.pool)
        .await
        .unwrap();
    let (revision, _) = pending(&server).await;
    call(&server, ALICE, Command::Remove { revision }).await.unwrap();
    assert_eq!(call(&server, ALICE, send_to(ADDRESS)).await.err(), limited);
}

/// A non-atomic count could give two different accounts the last global slot.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn simultaneous_requests_share_one_global_budget() {
    let server = enabled().await;
    for i in 0..39 {
        call(
            &server,
            &format!("did:web:u{i}.example"),
            send_to(&format!("u{i}@x.test")),
        )
        .await
        .unwrap();
    }
    let (alice, bob) = tokio::join!(
        call(&server, ALICE, send_to(ADDRESS)),
        call(&server, BOB, send_to("bob@x.test")),
    );
    let limited = StatusCode::TOO_MANY_REQUESTS;
    assert!(matches!((alice.err(), bob.err()), (None, Some(e)) | (Some(e), None) if e == limited));
}
