use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};

use super::*;
use crate::auth::store::SessionStore;

async fn stores() -> (sqlx::PgPool, SessionStore, SessionStore, String, SessionRef) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("service migrations");
    let first = SessionStore::new(pool.clone(), [79; 32]);
    let second = SessionStore::new(pool.clone(), [79; 32]);
    let cookie = first
        .create_session(&json!({"grant":"original"}), Utc::now() + chrono::Duration::minutes(2))
        .await
        .expect("browser session");
    let session = SessionRef::from_cookie(&cookie).expect("session reference");
    (pool, first, second, cookie, session)
}

fn fixture() -> Choice {
    Choice {
        owner: "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".into(),
        provider: "https://player.example.com".into(),
        target: Target::Selected {
            space: "at:space/did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/at.motet.pilot.space.membersScene/3k5c5oqqa2222"
                .parse()
                .expect("scene"),
            generation: None,
            open_attempt: None,
        },
    }
}

/// A slow writer should not lose the scene when the opening claim would have
/// expired. The choice must still end no later than its login.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn attaching_a_scene_receipt_replaces_the_claim_deadline_but_not_the_session_limit() {
    let (pool, first, second, _, session) = stores().await;
    let opening = Stamp::new(Purpose::Read, Phase::Opening);
    let claim = Choice {
        target: Target::Opening(Uuid::new_v4()),
        ..fixture()
    };
    let claim_deadline = Instant::now() + Duration::from_secs(30);
    assert!(
        first
            .begin_scene_slot(&session, opening, &claim, claim_deadline)
            .await
            .expect("opening claim")
    );
    let selected = opening.at(Phase::Selected);
    let writing = Instant::now() + Duration::from_hours(1);
    assert!(
        second
            .replace_scene_slot(&session, opening, selected, &fixture(), writing)
            .await
            .expect("attach receipt")
    );
    let slot = first.scene_slot(&session).await.expect("status").expect("receipt");
    assert!(slot.deadline > claim_deadline);
    let bounded: bool = sqlx::query_scalar(
        "SELECT c.expires_at <= s.expires_at FROM service.members_scene_continuations c \
         JOIN service.oauth_sessions s ON s.id = c.session_id WHERE c.id = $1",
    )
    .bind(selected.id)
    .fetch_one(&pool)
    .await
    .expect("session bound");
    assert!(bounded);
}

/// Separate processes cannot each choose a scene for one live cookie or act
/// on the stale status displayed before a newer phase.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn replicas_admit_only_one_live_choice_and_compare_the_displayed_phase() {
    let (_, first, second, _, session) = stores().await;
    let a = Stamp::new(Purpose::Read, Phase::Selected);
    let b = Stamp::new(Purpose::Read, Phase::Selected);
    let deadline = Instant::now() + Duration::from_secs(30);
    let choice = fixture();
    let (a_won, b_won) = tokio::join!(
        first.begin_scene_slot(&session, a, &choice, deadline),
        second.begin_scene_slot(&session, b, &choice, deadline),
    );
    let a_won = a_won.expect("first replica result");
    assert_ne!(a_won, b_won.expect("second replica result"));
    let winner = if a_won { a } else { b };
    let nonce = Uuid::new_v4();
    assert!(
        second
            .mark_scene_slot(&session, winner, None, Phase::Authorizing, Some(nonce), 0)
            .await
            .expect("begin phase")
    );
    assert!(
        !first
            .cancel_scene_slot(&session, winner)
            .await
            .expect("compare stale phase")
    );
    let slot = first
        .scene_slot(&session)
        .await
        .expect("live status")
        .expect("current choice");
    assert_eq!(slot.stamp, winner.at(Phase::Authorizing));
    let selection = slot
        .into_selection(session)
        .expect("restored after the second replica writes");
    assert!(selection.deadline() <= deadline);
}

/// A provider may return a valid grant after cancellation; it must not replace
/// the prior grant or advance a different choice, even on another replica.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cancelled_or_expired_callback_cannot_clobber_a_new_choice_or_session() {
    let (pool, first, second, cookie, session) = stores().await;
    let start = Instant::now();
    let deadline = start + Duration::from_secs(30);
    let choice = fixture();
    for expiry in [false, true] {
        let old = Stamp::new(Purpose::Read, Phase::Selected);
        assert!(
            first
                .begin_scene_slot(&session, old, &choice, deadline)
                .await
                .expect("old choice")
        );
        let nonce = Uuid::new_v4();
        let pending = old.at(Phase::Authorizing);
        assert!(
            first
                .mark_scene_slot(&session, old, None, Phase::Authorizing, Some(nonce), 0)
                .await
                .expect("old callback")
        );
        if expiry {
            sqlx::query("UPDATE service.members_scene_continuations SET expires_at = clock_timestamp() WHERE id = $1")
                .bind(old.id)
                .execute(&pool)
                .await
                .expect("older observation expired");
            assert!(second.scene_slot(&session).await.expect("status").is_none());
        } else {
            assert!(
                second
                    .cancel_scene_slot(&session, pending)
                    .await
                    .expect("cancel exact phase")
            );
        }
        let new = Stamp::new(Purpose::Read, Phase::Selected);
        assert!(
            second
                .begin_scene_slot(&session, new, &choice, deadline)
                .await
                .expect("new choice after cancellation or expiry")
        );
        assert!(
            !first
                .install_scene_consent(&session, pending, nonce, 0, &json!({"grant":"late"}))
                .await
                .expect("stale callback")
        );
        let unchanged = second
            .stable_session::<Value>(&session)
            .await
            .expect("session")
            .expect("same browser");
        assert_eq!(unchanged.generation, 0);
        assert_eq!(unchanged.grant["grant"], "original");
        assert_eq!(
            first
                .scene_slot(&session)
                .await
                .expect("status")
                .expect("new slot")
                .stamp,
            new
        );
        assert!(
            second
                .cancel_scene_slot(&session, new)
                .await
                .expect("cancel replacement")
        );
    }
    let open = Stamp::new(Purpose::Read, Phase::Selected);
    let nonce = Uuid::new_v4();
    assert!(
        first
            .begin_scene_slot(&session, open, &choice, deadline)
            .await
            .expect("select again")
    );
    assert!(
        first
            .mark_scene_slot(&session, open, None, Phase::Authorizing, Some(nonce), 0)
            .await
            .expect("authorizing")
    );
    second.revoke(&cookie).await.expect("sign out in another replica");
    assert!(
        !first
            .install_scene_consent(&session, open.at(Phase::Authorizing), nonce, 0, &json!({}))
            .await
            .expect("revoked callback")
    );
    assert!(first.scene_slot(&session).await.expect("status").is_none());
}

/// Exactly one callback can install a grant and its advisory result together.
/// A valid grant or nonce for a different phase must not mark the choice ready.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn callback_commits_one_grant_and_ready_phase_together() {
    let (_, first, second, _, session) = stores().await;
    let initial = Stamp::new(Purpose::Read, Phase::Selected);
    let choice = fixture();
    let deadline = Instant::now() + Duration::from_secs(30);
    assert!(
        first
            .begin_scene_slot(&session, initial, &choice, deadline)
            .await
            .expect("stage")
    );
    let nonce = Uuid::new_v4();
    assert!(
        first
            .mark_scene_slot(&session, initial, None, Phase::Authorizing, Some(nonce), 0)
            .await
            .expect("authorize")
    );
    let pending = initial.at(Phase::Authorizing);
    let grant = json!({"grant":"new"});
    assert!(
        !second
            .install_scene_consent(&session, pending, Uuid::new_v4(), 0, &grant)
            .await
            .expect("wrong nonce")
    );
    let (a, b) = tokio::join!(
        first.install_scene_consent(&session, pending, nonce, 0, &grant),
        second.install_scene_consent(&session, pending, nonce, 0, &grant)
    );
    assert_ne!(a.expect("first callback"), b.expect("racing callback"));
    let slot = first
        .scene_slot(&session)
        .await
        .expect("status")
        .expect("completed slot");
    assert_eq!(slot.stamp, initial.at(Phase::Ready));
    let live = second
        .stable_session::<Value>(&session)
        .await
        .expect("live")
        .expect("same browser");
    assert_eq!(live.generation, 1);
    assert_eq!(live.grant, grant);
    let next = Stamp::new(Purpose::Post, Phase::Selected);
    assert!(
        first
            .replace_scene_slot(
                &session,
                slot.stamp,
                next,
                &slot.choice,
                deadline + Duration::from_secs(60)
            )
            .await
            .expect("explicit post choice")
    );
    let slot = second
        .scene_slot(&session)
        .await
        .expect("status")
        .expect("rotated choice");
    assert_eq!(slot.stamp, next);
    assert!(slot.deadline <= deadline);
}

/// A provider reply cannot consume the original pending grant from a different
/// live login in the same browser, or through either older callback purpose.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn scene_callback_pending_requires_original_session_and_binding() {
    let (_, first, second, _, original) = stores().await;
    let deadline = Utc::now() + chrono::Duration::seconds(30);
    let other_cookie = second
        .create_session(&json!({"grant":"other"}), deadline)
        .await
        .expect("second live browser login");
    let other = SessionRef::from_cookie(&other_cookie).expect("second session reference");
    assert_ne!(other, original);
    let payload = json!({"grant":"original pending"});
    let binding = generate_state();
    let state = "scene-callback-unseal";
    first
        .store_scene_pending(state, &original, &binding, &payload, deadline)
        .await
        .expect("stored scene pending");
    assert_eq!(
        second
            .consume_scene_pending::<Value>(state, &other, &binding)
            .await
            .expect("wrong session"),
        None
    );
    assert_eq!(
        second
            .consume_scene_pending::<Value>(state, &original, "another binding")
            .await
            .expect("wrong cookie"),
        None
    );
    assert_eq!(
        second
            .consume_private_pending::<Value>(state, &binding)
            .await
            .expect("private create callback cannot take scene pending"),
        None
    );
    assert_eq!(
        second
            .consume_pending::<Value>(state, &binding)
            .await
            .expect("login callback cannot take scene pending"),
        None
    );
    assert_eq!(
        second
            .consume_scene_pending::<Value>(state, &original, &binding)
            .await
            .expect("original can still open on another replica"),
        Some(payload)
    );
    assert_eq!(
        second
            .consume_scene_pending::<Value>(state, &original, &binding)
            .await
            .expect("state cannot replay"),
        None
    );
}
