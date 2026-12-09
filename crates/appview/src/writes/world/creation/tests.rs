use std::collections::HashMap;

use atproto_identity::key::{KeyData, KeyType, generate_key, to_public};
use atproto_identity::plc::{Operation, ServiceEndpoint, UnsignedOperation};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use motet_lexicons::at_motet_pilot_tenor_reservemembersworld::ReserveMembersWorldOutput;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::store::{SessionRef, SessionStore};

use super::genesis;
use super::store::{Attempt, Created, Current, Draft, Error, Phase, Signed, Store};

const OWNER: &str = "did:web:owner.example";
const PROVIDER: &str = "https://pds.example";
const TENOR: &str = "did:web:tenor.example";
const ENDPOINT: &str = "https://tenor.example/";
const HANDLE: &str = "world.example";

fn current(session: SessionRef) -> Current<'static> {
    Current {
        owner: OWNER,
        session,
        provider: PROVIDER,
        tenor: TENOR,
        endpoint: ENDPOINT,
    }
}

fn public_key(private: &KeyData) -> String {
    to_public(private).expect("public key").to_string()
}

fn genesis_fixture() -> (UnsignedOperation, KeyData, Draft, ReserveMembersWorldOutput) {
    let owner = generate_key(KeyType::P256Private).expect("rotation key");
    let signing = generate_key(KeyType::K256Private).expect("signing key");
    let kem = generate_key(KeyType::P256Private).expect("Space key");
    let draft = Draft {
        handle: HANDLE.into(),
        name: "World".into(),
        rotation_key: public_key(&owner),
    };
    let unsigned = Operation::new_genesis(
        vec![draft.rotation_key.clone()],
        HashMap::from([
            ("atproto".into(), public_key(&signing)),
            ("atproto_kem".into(), public_key(&kem)),
        ]),
        vec![format!("at://{HANDLE}")],
        HashMap::from([
            (
                "atproto_pds".into(),
                ServiceEndpoint::new("AtprotoPersonalDataServer".into(), ENDPOINT.into()),
            ),
            (
                "motet_tenor".into(),
                ServiceEndpoint::new("MotetTenor".into(), ENDPOINT.into()),
            ),
        ]),
    );
    let receipt = ReserveMembersWorldOutput {
        expires_at: Utc::now().timestamp() + 3600,
        signing_bytes: URL_SAFE_NO_PAD.encode(atproto_dasl::to_vec(&unsigned).expect("canonical signing bytes")),
        operation: serde_json::to_value(&unsigned).expect("reservation"),
        reservation: URL_SAFE_NO_PAD.encode([7; 32]),
        extra: serde_json::Map::new(),
    };
    (unsigned, owner, draft, receipt)
}

#[test]
fn consent_binds_the_exact_reserved_genesis_and_owner_signature() {
    let (unsigned, owner, draft, receipt) = genesis_fixture();
    let reserved = genesis::validate_reservation(draft, receipt, ENDPOINT).expect("reservation matches intent");
    let operation = unsigned.clone().sign(&owner).expect("sign genesis");
    let raw = serde_json::to_value(&operation).expect("signed genesis JSON");
    let signed = genesis::validate_signature(&reserved, raw.clone()).expect("valid owner signature");
    assert_eq!(
        signed.did,
        atproto_identity::plc::Did::from_genesis(&operation)
            .expect("signed DID")
            .to_string()
    );

    let wrong_key = generate_key(KeyType::P256Private).expect("unrelated private key");
    let wrong = unsigned.sign(&wrong_key).expect("valid signature for wrong owner");
    assert!(genesis::validate_signature(&reserved, serde_json::to_value(wrong).expect("genesis JSON")).is_err());
    let mut renamed = raw.clone();
    renamed["alsoKnownAs"] = json!(["at://other.example"]);
    assert!(genesis::validate_signature(&reserved, renamed).is_err());
    let mut augmented = raw;
    augmented["extraAudience"] = json!("public");
    assert!(genesis::validate_signature(&reserved, augmented).is_err());
}

async fn stage(store: &Store<'_>, id: Uuid, current: &Current<'_>) -> (Attempt, Signed) {
    let row = store.prepare(id, current).await.expect("record prepare");
    let (unsigned, owner, draft, receipt) = genesis_fixture();
    let row = store
        .advance(row, Phase::Reserving { draft })
        .await
        .expect("pin immutable request");
    let Phase::Reserving { draft } = row.phase() else {
        panic!("expected reserve in progress");
    };
    let reservation = genesis::validate_reservation(
        Draft {
            handle: draft.handle.clone(),
            name: draft.name.clone(),
            rotation_key: draft.rotation_key.clone(),
        },
        receipt,
        ENDPOINT,
    )
    .expect("reserve accepted");
    let raw = serde_json::to_value(unsigned.sign(&owner).expect("owner signature")).expect("signed operation");
    let signed = genesis::validate_signature(&reservation, raw).expect("exact signed operation");
    let reserved = store
        .advance(row, Phase::Reserved { reservation })
        .await
        .expect("reserve durable");
    let staged = store
        .advance(reserved, Phase::Staged { signed: signed.clone() })
        .await
        .expect("signed attempt staged");
    (staged, signed)
}

async fn independent(pool: &PgPool) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("independent AppView database pool")
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn cancel_and_finish_share_one_gate_across_appviews() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let peer = independent(&pool).await;
    let vault = SessionStore::new(pool.clone(), [9; 32]);
    let peer_vault = SessionStore::new(peer.clone(), [9; 32]);
    let store = Store {
        pool: &pool,
        seal: &vault,
    };
    let other = Store {
        pool: &peer,
        seal: &peer_vault,
    };
    let session = SessionRef::from_db(&[1; 32]).expect("session");
    let id = Uuid::now_v7();
    let (staged, signed) = stage(&store, id, &current(session)).await;
    let fingerprint = signed.fingerprint;
    let other_snapshot = other.load(id, OWNER, session).await.expect("the same staged attempt");
    let (finish, cancel) = tokio::join!(
        store.advance(staged, Phase::Finishing { signed }),
        other.cancel(&other_snapshot)
    );
    match (finish, cancel) {
        (Ok(_), Err(Error::Conflict)) => {
            let saved = other
                .load(id, OWNER, session)
                .await
                .expect("uncertain finish is recoverable");
            assert!(matches!(saved.phase(), Phase::Finishing { signed } if signed.fingerprint == fingerprint));
        }
        (Err(Error::Conflict), Ok(())) => {
            assert!(matches!(other.load(id, OWNER, session).await, Err(Error::Expired)));
            let scrubbed: bool =
                sqlx::query_scalar("SELECT sealed IS NULL FROM service.members_world_attempts WHERE id = $1")
                    .bind(id)
                    .fetch_one(&peer)
                    .await
                    .expect("canceled row");
            assert!(scrubbed, "winning cancel must not keep publication-capable genesis");
        }
        _ => panic!("exactly one worker may abandon or cross the dispatch boundary"),
    }
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn expiry_cannot_discard_an_uncertain_finish_or_reopen_a_draft() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let peer = independent(&pool).await;
    let vault = SessionStore::new(pool.clone(), [9; 32]);
    let peer_vault = SessionStore::new(peer.clone(), [9; 32]);
    let store = Store {
        pool: &pool,
        seal: &vault,
    };
    let other = Store {
        pool: &peer,
        seal: &peer_vault,
    };
    let session = SessionRef::from_db(&[1; 32]).expect("session");
    let active = Uuid::now_v7();
    let (ready, signed) = stage(&store, active, &current(session)).await;
    store
        .advance(ready, Phase::Finishing { signed: signed.clone() })
        .await
        .expect("commit before PLC I/O");
    let draft_id = Uuid::now_v7();
    let (draft, never_sent) = stage(&other, draft_id, &current(session)).await;
    sqlx::query("UPDATE service.members_world_attempts SET expires_at = clock_timestamp() - interval '1 minute'")
        .execute(&peer)
        .await
        .expect("advance expiry boundary");
    let (racing, cleaned) = tokio::join!(
        other.advance(draft, Phase::Finishing { signed: never_sent }),
        store.reap_drafts()
    );
    assert!(matches!(racing, Err(Error::Conflict)));
    cleaned.expect("sweep old draft");
    assert!(matches!(
        other.prepare(draft_id, &current(session)).await,
        Err(Error::Expired)
    ));
    assert!(matches!(
        other
            .load(active, OWNER, SessionRef::from_db(&[2; 32]).expect("new session"))
            .await,
        Err(Error::NotFound)
    ));
    let pending = other
        .load(active, OWNER, session)
        .await
        .expect("exact operation after expiry and reconnect");
    assert!(matches!(pending.phase(), Phase::Finishing { signed: original }
        if original.genesis == signed.genesis && original.fingerprint == signed.fingerprint));
    let world = signed.did.clone();
    store
        .advance(
            pending,
            Phase::Created {
                created: Created {
                    world: signed.did,
                    handle: signed.handle,
                    fingerprint: signed.fingerprint,
                },
            },
        )
        .await
        .expect("store the observed receipt");
    let found = other.created(OWNER, &world).await.expect("known World receipt");
    assert!(matches!(found.phase(), Phase::Created { created } if created.world == world));
    assert!(matches!(
        other.created("did:web:outsider.example", &world).await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn recovery_can_complete_only_an_exact_finishing_attempt_without_rebinding() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.expect("migrations");
    let vault = SessionStore::new(pool.clone(), [9; 32]);
    let store = Store {
        pool: &pool,
        seal: &vault,
    };
    let original = SessionRef::from_db(&[1; 32]).expect("original session");
    let replacement = SessionRef::from_db(&[2; 32]).expect("replacement session");
    let id = Uuid::now_v7();
    let (draft, signed) = stage(&store, id, &current(original)).await;
    assert!(
        matches!(
            store.load_for_recovery(id, &current(replacement)).await,
            Err(Error::NotFound)
        ),
        "an unsent draft cannot be recovered into the writer"
    );
    store
        .advance(draft, Phase::Finishing { signed: signed.clone() })
        .await
        .expect("durable original finish");
    for wrong in [
        current(original),
        Current {
            owner: "did:web:outsider.example",
            ..current(replacement)
        },
        Current {
            provider: "https://different-provider.example",
            ..current(replacement)
        },
        Current {
            tenor: "did:web:different-tenor.example",
            ..current(replacement)
        },
        Current {
            endpoint: "https://different-tenor.example",
            ..current(replacement)
        },
    ] {
        assert!(matches!(
            store.load_for_recovery(id, &wrong).await,
            Err(Error::NotFound)
        ));
    }
    let found = store
        .load_for_recovery(id, &current(replacement))
        .await
        .expect("eligible same-owner attempt");
    assert!(matches!(found.phase(), Phase::Finishing { signed: saved } if saved.genesis == signed.genesis));
    assert!(
        matches!(store.load(id, OWNER, replacement).await, Err(Error::NotFound)),
        "eligibility does not give the new cookie normal finish access"
    );
    let receipt = super::checked_created(&signed, signed.did.clone(), signed.handle.clone(), "membersOnly")
        .expect("matching complete receipt");
    store
        .advance(found, Phase::Created { created: receipt })
        .await
        .expect("record the exact completed receipt");
    assert!(
        matches!(
            store.load_for_recovery(id, &current(replacement)).await,
            Err(Error::NotFound)
        ),
        "an already observed receipt is not a new recovery intent"
    );
    assert!(
        matches!(store.load(id, OWNER, replacement).await, Err(Error::NotFound)),
        "the finished row must still not be rebound"
    );
    let original_row = store.load(id, OWNER, original).await.expect("original binding remains");
    let Phase::Created { created } = original_row.phase() else {
        panic!("the original session must see the completed receipt");
    };
    assert_eq!(created.world, signed.did);
    assert_eq!(created.fingerprint, signed.fingerprint);
    assert!(
        store.created(OWNER, &signed.did).await.is_ok(),
        "known-DID reentry can retrieve the saved owner receipt"
    );
}
