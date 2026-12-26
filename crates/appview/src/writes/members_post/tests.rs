use chrono::{Duration, Utc};
use proptest::prelude::*;
use sqlx::PgPool;

use super::store::Error;
use super::*;
use crate::auth::store::SessionStore;

const AUTHOR: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const WORLD: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const PROVIDER: &str = "https://pds.example.com";
const TENOR: &str = "https://tenor.example.com/";
const PRIVATE_MARKER: &str = "prose must not be recoverable from the attempt";

fn space() -> SpaceUri {
    format!("at:space/{WORLD}/at.motet.pilot.space.membersScene/3k5c5oqqa2222")
        .parse()
        .expect("fixture Space")
}

fn draft(body: &str) -> Draft {
    Draft {
        body: body.into(),
        register: Register::InCharacter,
        member_character: None,
        roll: None,
    }
}

fn pin(draft: &Draft, created_at: &str, rkey: &str) -> Pin {
    let space = space();
    let cid = record_cid(&draft.record(&space, created_at)).expect("fixture record CID");
    Pin {
        space: space.to_string(),
        generation: 1,
        tenor: TENOR.into(),
        rkey: rkey.into(),
        cid: cid.to_string(),
        created_at: created_at.into(),
        register: draft.register,
        op: Uuid::now_v7(),
    }
}

/// Changing speakers must not replay a different admission, even for identical prose.
#[test]
fn a_private_attempt_cannot_change_or_drop_the_speaking_role() {
    let mut original = draft(PRIVATE_MARKER);
    let created = "2026-12-01T00:00:00Z";
    let key = "3k5c5oqqa2223";
    let narrator = pin(&original, created, key);
    let role = "3k5c5oqqa2224";
    original.member_character = Some(role.into());
    assert!(narrator.record(&space(), &original).is_err());
    let speaking = pin(&original, created, key);
    let record = speaking.record(&space(), &original).expect("exact retry");
    assert_eq!(record["memberCharacter"], role);
    assert!(record.get("character").is_none());
    for different in [Some("3k5c5oqqa2225".into()), None] {
        original.member_character = different;
        assert!(speaking.record(&space(), &original).is_err());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// If the CID omitted the roll, changing only the dice could reuse an old admission.
    #[test]
    fn private_pins_require_the_same_dice_even_with_identical_prose(
        count in 1..=20i64,
        sides in 2..=1000i64,
        modifier in -1000..=1000i64,
        in_character in any::<bool>(),
    ) {
        let register = if in_character { "in-character" } else { "out-of-character" };
        let roll = json!({"count": count, "sides": sides, "modifier": modifier});
        let mut original: Draft = serde_json::from_value(json!({
            "body": PRIVATE_MARKER, "register": register, "roll": roll,
        })).expect("valid private post");
        let pin = pin(&original, "2026-12-01T00:00:00Z", "3k5c5oqqa2223");
        let record = pin.record(&space(), &original).expect("exact retry");
        prop_assert_eq!(&record["roll"], &roll);
        let changed = original.roll.as_mut().expect("dice");
        changed.sides = if sides == 2 { 3 } else { 2 };
        prop_assert!(pin.record(&space(), &original).is_err());
        original.roll = None;
        prop_assert!(pin.record(&space(), &original).is_err());
    }
}

async fn session(vault: &SessionStore) -> Binding<'static> {
    let cookie = vault
        .create_session(&json!({"did":AUTHOR}), Utc::now() + Duration::hours(2))
        .await
        .expect("test browser session");
    Binding {
        author: AUTHOR,
        provider: PROVIDER,
        session: SessionRef::from_cookie(&cookie).expect("session"),
    }
}

async fn peer(pool: &PgPool) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("peer AppView pool")
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn racing_different_drafts_commit_one_immutable_pin_without_retaining_prose() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let replica = peer(&pool).await;
    let vault = SessionStore::new(pool.clone(), [44; 32]);
    let mirror = SessionStore::new(replica.clone(), [44; 32]);
    let left = Journal {
        pool: &pool,
        seal: &vault,
    };
    let right = Journal {
        pool: &replica,
        seal: &mirror,
    };
    let browser = session(&vault).await;
    let different_login = session(&vault).await;
    let id = Uuid::now_v7();
    let mut first = draft(PRIVATE_MARKER);
    let mut second = draft("a different private draft");
    for draft in [&mut first, &mut second] {
        draft.roll = Some(RollRequest {
            count: 2,
            sides: 6,
            modifier: -3,
            extra: serde_json::Map::new(),
        });
    }
    let (a, b) = tokio::join!(
        left.accept(&browser, id, pin(&first, "2026-12-01T00:00:00Z", "3k5c5oqqa2223")),
        right.accept(&browser, id, pin(&second, "2026-12-01T00:00:01Z", "3k5c5oqqa2224")),
    );
    let a = a.expect("first accepted pin");
    let b = b.expect("racing request sees the accepted pin");
    assert_eq!(a.pin.rkey, b.pin.rkey);
    assert_eq!(a.pin.cid, b.pin.cid);
    assert_eq!(a.pin.op, b.pin.op);
    let matched = [&first, &second]
        .into_iter()
        .filter(|draft| a.pin.record(&space(), draft).is_ok())
        .count();
    assert_eq!(matched, 1, "exactly one request body may ever use the accepted pin");
    assert!(
        right
            .load(&different_login, id)
            .await
            .expect("new login lookup")
            .is_none()
    );

    let sealed: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM service.members_post_attempts WHERE id = $1")
        .bind(id)
        .fetch_one(&replica)
        .await
        .expect("one metadata row");
    let payload: Value = mirror
        .open_members_post(browser.session, id, sealed)
        .expect("fixture decrypts the attempt");
    let pin = payload
        .get("pin")
        .and_then(Value::as_object)
        .expect("sealed pin object");
    assert_eq!(pin.len(), 8);
    assert!(!payload.to_string().contains(PRIVATE_MARKER));
    assert!(!payload.to_string().contains("a different private draft"));
    assert!(!pin.contains_key("body"));
    assert!(!pin.contains_key("roll"));
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_stale_replica_cannot_replace_the_recovery_phase_after_losing_its_claim() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let replica = peer(&pool).await;
    let vault = SessionStore::new(pool.clone(), [51; 32]);
    let mirror = SessionStore::new(replica.clone(), [51; 32]);
    let left = Journal {
        pool: &pool,
        seal: &vault,
    };
    let right = Journal {
        pool: &replica,
        seal: &mirror,
    };
    let browser = session(&vault).await;
    let id = Uuid::now_v7();
    left.accept(
        &browser,
        id,
        pin(&draft(PRIVATE_MARKER), "2026-12-01T00:00:00Z", "3k5c5oqqa2223"),
    )
    .await
    .expect("stage immutable metadata");
    let stale = left.claim(&browser, id).await.expect("first claim");
    left.advance(&browser, id, &stale, Progress::WriteUnconfirmed)
        .await
        .expect("mark possibly sent");
    assert!(matches!(right.claim(&browser, id).await, Err(Error::Busy)));
    sqlx::query("UPDATE service.members_post_attempts SET claim_until = clock_timestamp() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("expire only the old claim");
    let live = right.claim(&browser, id).await.expect("a second replica takes over");
    assert!(matches!(live.attempt.progress, Progress::WriteUnconfirmed));
    right
        .advance(&browser, id, &live, Progress::AdmissionUnconfirmed)
        .await
        .expect("body already confirmed");
    assert!(matches!(
        left.advance(&browser, id, &stale, Progress::AwaitingAdmission).await,
        Err(Error::Busy)
    ));
    left.release(&browser, id, stale)
        .await
        .expect("stale release is harmless");
    assert!(matches!(left.claim(&browser, id).await, Err(Error::Busy)));
    right
        .advance(
            &browser,
            id,
            &live,
            Progress::Admitted {
                epoch: 2,
                seq: 3,
                published: true,
            },
        )
        .await
        .expect("exact final receipt");
    right.release(&browser, id, live).await.expect("recovery complete");
    assert!(matches!(
        left.load(&browser, id)
            .await
            .expect("status")
            .expect("retained")
            .progress,
        Progress::Admitted {
            epoch: 2,
            seq: 3,
            published: true
        }
    ));
}

/// Old store rows and old authority replies say where a decision landed, not
/// that its signed record became durable. Explicit non-booleans fail closed.
#[test]
fn only_an_affirmative_admitted_marker_is_publication_evidence() {
    let legacy = json!({"status":"admitted","epoch":2,"seq":3});
    let progress: Progress = serde_json::from_value(legacy.clone()).expect("legacy journal row");
    assert!(!progress.final_result());
    assert_eq!(serde_json::to_value(progress).expect("legacy wire"), legacy);
    assert!(matches!(
        Decision::decode(legacy),
        Ok(Decision::Admitted {
            epoch: 2,
            seq: 3,
            published: false
        })
    ));
    for affirmed in [false, true] {
        let reply = json!({"status":"admitted","epoch":2,"seq":3,"published":affirmed});
        let stored: Progress = serde_json::from_value(reply.clone()).expect("stored progress");
        assert_eq!(stored.final_result(), affirmed);
        assert!(matches!(Decision::decode(reply), Ok(Decision::Admitted { published, .. }) if published == affirmed));
    }
    for invalid in [Value::Null, json!("true"), json!(1), json!({})] {
        let reply = json!({"status":"admitted","epoch":2,"seq":3,"published":invalid});
        assert!(serde_json::from_value::<Progress>(reply.clone()).is_err());
        assert!(Decision::decode(reply).is_err());
    }
    assert!(Decision::decode(json!({"status":"pending","published":true})).is_err());
}

/// The journal reads the committed place under the owned claim. A stale place
/// or contradictory answer cannot replace it, and an omission cannot unpublish it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_legacy_admission_can_only_gain_publication_at_its_original_place() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let replica = peer(&pool).await;
    let vault = SessionStore::new(pool.clone(), [47; 32]);
    let mirror = SessionStore::new(replica.clone(), [47; 32]);
    let left = Journal {
        pool: &pool,
        seal: &vault,
    };
    let right = Journal {
        pool: &replica,
        seal: &mirror,
    };
    let browser = session(&vault).await;
    let id = Uuid::now_v7();
    left.accept(
        &browser,
        id,
        pin(&draft(PRIVATE_MARKER), "2026-12-01T00:00:00Z", "3k5c5oqqa2223"),
    )
    .await
    .expect("accepted immutable pin");
    let legacy = json!({"status":"admitted","epoch":2,"seq":3});
    sqlx::query("UPDATE service.members_post_attempts SET outcome = $2 WHERE id = $1")
        .bind(id)
        .bind(&legacy)
        .execute(&pool)
        .await
        .expect("historical persisted decision");
    let claim = right.claim(&browser, id).await.expect("new AppView opens old journal");
    assert!(!claim.attempt.progress.final_result());
    for wrong in [
        Progress::AwaitingAdmission,
        Progress::Refused {
            reason: Refusal::SceneClosed,
        },
        Progress::Admitted {
            epoch: 2,
            seq: 4,
            published: true,
        },
    ] {
        assert!(matches!(
            right.advance(&browser, id, &claim, wrong).await,
            Err(Error::Contradiction)
        ));
    }
    let view = || async {
        let loaded = left
            .load(&browser, id)
            .await
            .expect("read outcome")
            .expect("saved decision");
        serde_json::to_value(loaded.progress).expect("wire")
    };
    assert_eq!(view().await, legacy);
    for (published, final_result) in [(false, false), (true, true), (false, true)] {
        let same_place = Progress::Admitted {
            epoch: 2,
            seq: 3,
            published,
        };
        let saved = right
            .advance(&browser, id, &claim, same_place)
            .await
            .expect("same place on the original claim");
        assert_eq!(saved.final_result(), final_result);
    }
    right.release(&browser, id, claim).await.expect("release claim");
    assert_eq!(
        view().await,
        json!({"status":"admitted","epoch":2,"seq":3,"published":true})
    );
    sqlx::query("UPDATE service.members_post_attempts SET outcome = $2 WHERE id = $1")
        .bind(id)
        .bind(json!({"status":"admitted","epoch":2,"seq":3,"published":null}))
        .execute(&pool)
        .await
        .expect("malformed historical payload");
    assert!(matches!(left.load(&browser, id).await, Err(Error::Unavailable)));
}
