use crate::MIGRATOR;
use crate::auth::store::SessionStore;
use chrono::Duration;
use serde_json::Value;

use super::*;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const SCENE_KEY: &str = "3k5c5oqqa2222";
const OTHER_KEY: &str = "3k5c5oqqa2223";

fn config() -> Config {
    Config {
        provider: "https://player.example.com".into(),
        tenor_audience: CreationAudience::parse("did:web:tenor.example.com").expect("bare host DID"),
        reserve: format!("rpc:{RESERVE_WORLD}?aud=did:web:tenor.example.com"),
        create: format!("rpc:{CREATE_WORLD}?aud=did:web:tenor.example.com"),
    }
}

/// Startup must accept the production default target when private consent is enabled.
/// Otherwise an opt-in can make the whole AppView fail to start.
#[tokio::test]
async fn creation_consent_uses_the_configured_bare_tenor_target() {
    use motet_net::{Fetcher, Policy, identity::DidResolver};

    let provider = "https://player.example.com";
    let host = "did:web:tenor.example.com";
    let fetcher = Fetcher::new(Policy::default()).expect("network policy");
    let resolver: Arc<dyn atproto_identity::traits::IdentityResolver> =
        Arc::new(DidResolver::new(fetcher.clone(), "https://plc.directory"));
    let client = crate::writes::client::Client::new(
        fetcher.clone(),
        Arc::clone(&resolver),
        "https://tenor.example.com",
        host,
    )
    .expect("creation client");
    let pool = sqlx::PgPool::connect_lazy("postgres://127.0.0.1/motet").expect("unused pool");
    let keys = tempfile::tempdir().expect("fixture keys");
    let signing = keys.path().join("signing");
    let session = keys.path().join("session");
    std::fs::write(&signing, [1; 32]).expect("signing key");
    std::fs::write(&session, [2; 32]).expect("session key");
    let auth = || {
        Server::new(
            pool.clone(),
            "https://app.example.com".into(),
            provider.into(),
            &signing,
            &session,
            fetcher.clone(),
            Arc::clone(&resolver),
        )
        .expect("unconfigured auth server")
    };
    let enabled = auth()
        .with_private_consent(provider, client.default_target().audience())
        .expect("private startup");
    assert!(enabled.private_consent_enabled());
    assert!(
        auth()
            .with_private_consent(provider, &format!("{host}#motet_tenor"))
            .is_err()
    );
}

/// Refuse responses that grant a different audience, drop baseline login, or
/// attach surprise write permission to an otherwise correct consent.
#[test]
fn a_completed_consent_has_exactly_the_requested_target_and_base() {
    let config = config();
    let space = format!("at:space/{WORLD}/{SCENE}/{SCENE_KEY}")
        .parse()
        .expect("fixture Space");
    let read = Target::Scene {
        space,
        generation: OTHER_KEY.into(),
        write: false,
    };
    let requested = read.scope(&config);
    let reordered = requested.split_ascii_whitespace().rev().collect::<Vec<_>>().join(" ");
    assert!(exact_grant(&reordered, &requested), "scope order is not authority");
    for returned in [
        requested.replace(SCENE_KEY, OTHER_KEY),
        requested.replace(
            "rpc:at.motet.pilot.play.openMembersScene?aud=*",
            "rpc:at.motet.pilot.play.openMembersScene?aud=did:web:wrong.example.com",
        ),
        requested.replace("repo:at.motet.pilot.profile ", ""),
        format!("{requested} space:{SCENE}?authority={WORLD}&action=create&collection={POST}"),
    ] {
        assert!(!exact_grant(&returned, &requested));
    }
}

/// Even with independent real consent codes, two AppView replicas must not
/// install different grants over the same observed owner session generation.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_one_consent_install_can_win_one_generation() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let first = SessionStore::new(pool.clone(), [62; 32]);
    let second = SessionStore::new(pool, [62; 32]);
    let original = json!({"did":WORLD, "scope":"initial grant"});
    let cookie = first
        .create_session(&original, Utc::now() + Duration::minutes(1))
        .await
        .expect("owner session");
    let session = SessionRef::from_cookie(&cookie).expect("owner reference");
    let a = json!({"did":WORLD, "scope":"first target"});
    let b = json!({"did":WORLD, "scope":"second target"});
    let (a_won, b_won) = tokio::join!(
        first.install_consent(&session, 0, &a),
        second.install_consent(&session, 0, &b)
    );
    let a_won = a_won.expect("first install result");
    assert_ne!(a_won, b_won.expect("second install result"), "only one callback wins");
    let current = second
        .get_session_by_ref::<Value>(&session)
        .await
        .expect("live session lookup")
        .expect("same session survives");
    assert_eq!(current.generation, 1);
    assert_eq!(current.grant, if a_won { a } else { b });
    second.revoke(&cookie).await.expect("ordinary logout");
    assert!(
        !first
            .install_consent(&session, 1, &original)
            .await
            .expect("stale attempt denied")
    );
}

/// Old AppView replicas only know the login purpose. They must never turn a
/// captured private callback into authorization to replace the owner session.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn legacy_pending_login_reader_cannot_open_private_consent() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let store = SessionStore::new(pool, [85; 32]);
    let deadline = Utc::now() + Duration::minutes(1);
    let ordinary_envelope = json!({"pending": {}, "return_to":"/"});
    store
        .store_private_pending("private_state", "browser", &ordinary_envelope, deadline)
        .await
        .expect("seal continuation under its private purpose");
    assert!(matches!(
        store.consume_pending::<Value>("private_state", "browser").await,
        Err(crate::auth::store::StoreError::Unseal)
    ));
    store
        .store_pending("ordinary_state", "browser", &ordinary_envelope, deadline)
        .await
        .expect("seal ordinary pending login");
    assert_eq!(
        store
            .consume_pending::<Value>("ordinary_state", "browser")
            .await
            .expect("ordinary envelope still compatible"),
        Some(ordinary_envelope)
    );
}
