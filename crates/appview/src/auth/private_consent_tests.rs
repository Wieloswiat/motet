use crate::MIGRATOR;
use crate::auth::store::SessionStore;
use chrono::Duration;
use serde_json::Value;

use super::*;

#[path = "private_consent/roster_tests.rs"]
mod roster_tests;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const SCENE_KEY: &str = "3k5c5oqqa2222";
const OTHER_KEY: &str = "3k5c5oqqa2223";

fn config() -> Config {
    Config {
        provider: "https://player.example.com".into(),
        tenor_audience: CreationAudience::parse("did:web:tenor.example.com").expect("bare host DID"),
        reserve: format!("rpc:{RESERVE_WORLD}?aud=did:web:tenor.example.com"),
        create: format!("rpc:{CREATE_WORLD}?aud=did:web:tenor.example.com"),
        receipt: format!("rpc:{LOOKUP_RECEIPT}?aud=did:web:tenor.example.com"),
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
        generation: Some(OTHER_KEY.into()),
        write: false,
    };
    let requested = read.scope(&config, SCOPE);
    let exact = format!("space:{SCENE}?authority={WORLD}&skey={SCENE_KEY}&action=read");
    assert!(exact_grant(&requested, &format!("{SCOPE} {exact}")));
    let Target::Scene { space, generation, .. } = read else {
        panic!("expected scene read intent")
    };
    let write = Target::Scene {
        space,
        generation,
        write: true,
    }
    .scope(&config, SCOPE);
    assert!(exact_grant(
        &write,
        &format!("{requested} space:{SCENE}?authority={WORLD}&skey={SCENE_KEY}&action=create&collection={POST}")
    ));
    let reordered = requested.split_ascii_whitespace().rev().collect::<Vec<_>>().join(" ");
    assert!(exact_grant(&reordered, &requested), "scope order is not authority");
    for returned in [
        requested.replace(SCENE_KEY, OTHER_KEY),
        format!("{requested} rpc:at.motet.pilot.play.openMembersScene?aud=*"),
        format!("{requested} rpc:at.motet.pilot.tenor.checkReaderAccess?aud=*"),
        requested.replace("repo:at.motet.pilot.profile ", ""),
        format!("{requested} space:{SCENE}?authority={WORLD}&action=create&collection={POST}"),
    ] {
        assert!(!exact_grant(&returned, &requested));
    }
}

/// Private approval must neither upgrade an old login nor drop a portrait
/// permission the player already uses. Copying the old grant wholesale would
/// also carry an unrelated scene or a previous Post into a Read request.
#[test]
fn private_approval_preserves_optional_login_permissions_and_replaces_the_private_target() {
    let target = Target::Scene {
        space: format!("at:space/{WORLD}/{SCENE}/{SCENE_KEY}").parse().unwrap(),
        generation: None,
        write: false,
    };
    let read = format!("space:{SCENE}?authority={WORLD}&skey={SCENE_KEY}&action=read");
    let other = format!("space:{SCENE}?authority={WORLD}&skey={OTHER_KEY}&action=create&collection={POST}");
    let legacy = SCOPE.replace("blob:image/jpeg ", "");
    let older = legacy.replace("rpc:at.motet.pilot.play.membership?aud=* ", "");
    for base in [SCOPE, &legacy, &older] {
        let current = format!("{other} {base} rpc:{OPEN_SCENE}?aud=* blob:image/jpeg2000");
        let requested = target.scope(&config(), &current);
        assert_eq!(
            requested,
            format!("{base} {read}"),
            "pending requests survive an upgrade"
        );
        assert!(login::has_required_scope(&requested));
        assert!(!exact_grant(&format!("{requested} {other}"), &requested));
    }
    let with_portrait = target.scope(&config(), SCOPE);
    let without_portrait = target.scope(&config(), &legacy);
    assert!(!exact_grant(&with_portrait, &without_portrait));
    assert!(!exact_grant(&without_portrait, &with_portrait));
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

#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn creation_capability_reads_only_the_current_browser_grant() {
    use axum::http::{StatusCode, header};
    use motet_lexicons::at_motet_pilot_getmembersworldcreationcapability as capability;

    let fixture = CreationFixture::new().await;
    let path = capability::NSID;
    let method = "GET";
    let enabled = fixture.call(true, method, path, Some(&fixture.owner), None, None).await;
    assert_eq!(enabled.0, StatusCode::OK);
    assert_eq!(enabled.1[header::CACHE_CONTROL], "private, no-store");
    assert!(!enabled.1.contains_key(header::SET_COOKIE));
    let available: capability::GetMembersWorldCreationCapabilityOutput = serde_json::from_value(enabled.2).unwrap();
    assert!(available.available);
    assert!(available.extra.is_empty());

    for (enabled, cookie) in [(false, &fixture.owner), (true, &fixture.unsupported)] {
        let response = fixture.call(enabled, method, path, Some(cookie), None, None).await;
        assert_eq!(response.0, StatusCode::OK);
        assert_eq!(response.2, json!({"available": false}));
    }
    let no_cookie = fixture.call(true, method, path, None, None, None).await;
    assert_eq!(no_cookie.0, StatusCode::UNAUTHORIZED);
    let cross_origin = fixture
        .call(
            true,
            method,
            path,
            Some(&fixture.owner),
            Some("https://other.example.com"),
            None,
        )
        .await;
    assert_eq!(cross_origin.0, StatusCode::UNAUTHORIZED);

    let tables: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM service.members_world_attempts), (SELECT COUNT(*) FROM service.oauth_pending_logins)",
    ).fetch_one(&fixture.pool).await.unwrap();
    assert_eq!(tables, (0, 0), "discovery must not make an attempt or start consent");
    fixture.assert_interrupted_refresh_untouched(path).await;
    fixture.assert_private_ready_wire().await;

    fixture.pool.close().await;
    let unavailable = fixture.call(true, method, path, Some(&fixture.owner), None, None).await;
    assert!(
        unavailable.0.is_server_error(),
        "a session database failure is not a disabled feature"
    );
    assert_ne!(unavailable.2, json!({"available": false}));
}

const CAP_ORIGIN: &str = "https://app.example.com";
const CAP_PROVIDER: &str = "https://player.example.com";

struct CreationFixture {
    pool: sqlx::PgPool,
    store: SessionStore,
    off: axum::Router,
    on: axum::Router,
    owner: String,
    unsupported: String,
}

impl CreationFixture {
    async fn new() -> Self {
        use motet_net::{Fetcher, Policy, identity::DidResolver};
        use motet_xrpc::Caller;
        use motet_xrpc::server::Authenticate;

        let pool = motet_testkit::services::database().await;
        MIGRATOR.run(&pool).await.unwrap();
        let fetcher = Fetcher::new(Policy::default()).unwrap();
        let resolver: Arc<dyn atproto_identity::traits::IdentityResolver> =
            Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.com"));
        let client = Arc::new(
            crate::writes::client::Client::new(
                fetcher.clone(),
                Arc::clone(&resolver),
                "https://tenor.example.com",
                "did:web:tenor.example.com",
            )
            .unwrap(),
        );
        let keys = tempfile::tempdir().unwrap();
        let signing = keys.path().join("signing");
        let seal = keys.path().join("seal");
        std::fs::write(&signing, [1; 32]).unwrap();
        std::fs::write(&seal, [2; 32]).unwrap();
        let auth = || {
            Server::new(
                pool.clone(),
                CAP_ORIGIN.into(),
                CAP_PROVIDER.into(),
                &signing,
                &seal,
                fetcher.clone(),
                Arc::clone(&resolver),
            )
            .unwrap()
        };
        let server = auth()
            .with_private_consent(CAP_PROVIDER, client.default_target().audience())
            .unwrap();
        let config = server.private_consent.as_ref().unwrap();
        let owner = Self::session(&server, WORLD, CAP_PROVIDER, &Target::Prepare.scope(config, SCOPE)).await;
        let unsupported = Self::session(
            &server,
            "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb",
            "https://other.example.com",
            SCOPE,
        )
        .await;
        let router = |auth: Arc<Server>| {
            let service: Authenticate = Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) }));
            let authenticate = auth.authenticate(service);
            let state = Arc::new(crate::api::State {
                pool: pool.clone(),
                auth,
                client: Arc::clone(&client),
            });
            crate::api::router(state, authenticate).unwrap()
        };
        let off = router(auth());
        let store = server.store.clone();
        let on = router(server);
        Self {
            pool,
            store,
            off,
            on,
            owner,
            unsupported,
        }
    }

    async fn session(server: &Server, did: &str, issuer: &str, scope: &str) -> String {
        let grant = Grant {
            did: did.into(),
            handle: "player.example.com".into(),
            pds: CAP_PROVIDER.into(),
            issuer: issuer.into(),
            token_endpoint: format!("{issuer}/oauth/token"),
            revocation_endpoint: None,
            access_token: "not used by this test".into(),
            refresh_token: "not used by this test".into(),
            expires_at: (Utc::now() + Duration::minutes(10)).timestamp(),
            scope: scope.into(),
            dpop_private_key: vec![1; 32],
        };
        server
            .store
            .create_session(&grant, Utc::now() + Duration::minutes(10))
            .await
            .unwrap()
    }

    async fn call(
        &self,
        enabled: bool,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
        body: Option<Value>,
    ) -> (axum::http::StatusCode, HeaderMap, Value) {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt as _;

        let router = if enabled { &self.on } else { &self.off };
        let mut req = Request::builder().method(method).uri(format!("/xrpc/{path}"));
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, format!("{}={cookie}", super::super::SESSION_COOKIE));
        }
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        let body = body.map_or_else(Body::empty, |json| Body::from(json.to_string()));
        let response = router.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 16 * 1024).await.unwrap();
        (parts.status, parts.headers, serde_json::from_slice(&bytes).unwrap())
    }

    async fn assert_interrupted_refresh_untouched(&self, path: &str) {
        use motet_lexicons::at_motet_pilot_getmembersworldattempt as status;

        let id = SessionRef::from_cookie(&self.owner).unwrap();
        sqlx::query("UPDATE service.oauth_sessions SET refreshing = true WHERE id = $1")
            .bind(id.as_bytes())
            .execute(&self.pool)
            .await
            .unwrap();
        for query in [path, &format!("{}?attempt={}", status::NSID, Uuid::new_v4())] {
            let response = self.call(true, "GET", query, Some(&self.owner), None, None).await;
            assert_eq!(response.0, axum::http::StatusCode::UNAUTHORIZED);
        }
        let state: (bool, bool) =
            sqlx::query_as("SELECT refreshing, revoked FROM service.oauth_sessions WHERE id = $1")
                .bind(id.as_bytes())
                .fetch_one(&self.pool)
                .await
                .unwrap();
        assert_eq!(state, (true, false), "a read must not recover or revoke this session");
        sqlx::query("UPDATE service.oauth_sessions SET refreshing = false WHERE id = $1")
            .bind(id.as_bytes())
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn assert_private_ready_wire(&self) {
        use motet_lexicons::at_motet_pilot_stagemembersworld as stage;
        let reply = self
            .call(
                true,
                "POST",
                stage::NSID,
                Some(&self.owner),
                Some(CAP_ORIGIN),
                Some(json!({"action":"prepare", "attempt":Uuid::new_v4()})),
            )
            .await;
        assert_eq!(reply.0, axum::http::StatusCode::OK);
        assert_eq!(reply.2, json!({}), "ready omits authorizeUrl instead of returning null");
        let wire: stage::StageMembersWorldOutput = serde_json::from_value(reply.2).unwrap();
        assert!(wire.authorize_url.is_none());
        assert!(wire.world.is_none(), "a ready consent is not a World or member receipt");
    }
}

/// A valid grant alone cannot spend a receipt proof, and a mismatched request
/// must not take it away from the original owner/attempt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_bound_live_receipt_lookup_can_spend_one_proof() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let first = SessionStore::new(pool.clone(), [62; 32]);
    let second = SessionStore::new(pool, [62; 32]);
    let grant = json!({"did":WORLD, "scope":"receipt scoped owner grant"});
    let expires_at = Utc::now() + Duration::minutes(1);
    let cookie = first.create_session(&grant, expires_at).await.expect("owner session");
    let owner = SessionRef::from_cookie(&cookie).expect("owner reference");
    let cookie = first
        .create_session(&grant, expires_at)
        .await
        .expect("other session, same owner");
    let other = SessionRef::from_cookie(&cookie).expect("different session reference");
    let attempt = Uuid::new_v4();
    let lookup = |attempt, world, fingerprint| {
        ReceiptLookup::from_finishing(
            owner,
            attempt,
            WORLD,
            "did:web:tenor.example.com",
            &"A".repeat(43),
            world,
            fingerprint,
        )
        .expect("durable attempt")
    };
    let proof_scope = |lookup: ReceiptLookup| {
        let intent = lookup.0;
        let Target::Receipt(binding) = intent.target else {
            panic!("receipt authority")
        };
        binding.proof_scope(intent.attempt).expect("serializable tuple")
    };
    let scope = proof_scope(lookup(attempt, WORLD, [1; 32]));
    assert!(
        !first
            .consume_receipt_proof(&owner, 0, &scope)
            .await
            .expect("scope is not proof")
    );
    assert!(
        first
            .install_receipt_consent(&owner, 0, &grant, &scope)
            .await
            .expect("approved callback")
    );
    for wrong in [
        proof_scope(lookup(Uuid::new_v4(), WORLD, [1; 32])),
        proof_scope(lookup(attempt, WORLD, [2; 32])),
        proof_scope(lookup(attempt, "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb", [1; 32])),
    ] {
        assert!(
            !second
                .consume_receipt_proof(&owner, 1, &wrong)
                .await
                .expect("wrong tuple")
        );
    }
    assert!(
        !first
            .consume_receipt_proof(&other, 1, &scope)
            .await
            .expect("wrong session")
    );
    let (a, b) = tokio::join!(
        first.consume_receipt_proof(&owner, 1, &scope),
        second.consume_receipt_proof(&owner, 1, &scope),
    );
    assert!(a.expect("first worker") ^ b.expect("second worker"));
    assert!(!first.consume_receipt_proof(&owner, 1, &scope).await.expect("spent"));
    assert!(
        first
            .install_receipt_consent(&owner, 1, &grant, &scope)
            .await
            .expect("fresh approved callback")
    );
    assert!(second.install_consent(&owner, 2, &grant).await.expect("later consent"));
    assert!(
        !first
            .consume_receipt_proof(&owner, 2, &scope)
            .await
            .expect("superseded proof")
    );
}

/// Roster entry does not reuse a creation grant or require a reservation.
/// A request from a different origin never gets even a consent or directory response.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn member_directory_is_controlled_same_origin_and_requires_exact_read_consent() {
    use axum::http::StatusCode;

    let fixture = CreationFixture::new().await;
    let path = format!("at.motet.pilot.getMemberScenes?world={WORLD}");
    // Route spelling must not change the cache policy on an authentication refusal.
    let encoded = path.replace(".getMemberScenes", ".%67etMemberScenes");
    let denied = fixture.call(true, "GET", &encoded, None, None, None).await;
    assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
    assert_eq!(denied.1[header::CACHE_CONTROL], "private, no-store");
    let absent = fixture
        .call(false, "GET", &path, Some(&fixture.owner), None, None)
        .await;
    assert_eq!(absent.0, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(absent.1[header::CACHE_CONTROL], "private, no-store");
    for (cookie, site) in [
        (None, None),
        (Some(fixture.owner.as_str()), Some("https://outside.example.com")),
    ] {
        let denied = fixture.call(true, "GET", &path, cookie, site, None).await;
        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);
        assert_eq!(denied.1[header::CACHE_CONTROL], "private, no-store");
        assert!(denied.2.get("sceneKeys").is_none());
    }
    let reference = SessionRef::from_cookie(&fixture.owner).expect("reader's cookie reference");
    let mut existing = fixture
        .store
        .stable_session::<Grant>(&reference)
        .await
        .unwrap()
        .expect("live reader");
    existing.grant.scope = Target::Roster(members(WORLD).expect("known roster")).scope(&config(), SCOPE);
    assert!(
        fixture
            .store
            .install_consent(&reference, existing.generation, &existing.grant)
            .await
            .unwrap()
    );
    let mut roster = fixture
        .store
        .stable_session::<Grant>(&reference)
        .await
        .unwrap()
        .expect("installed roster grant");
    roster.grant.scope = SCOPE.into();
    assert!(
        fixture
            .store
            .install_consent(&reference, roster.generation, &roster.grant)
            .await
            .unwrap()
    );
    let consent = fixture
        .call(true, "GET", &path, Some(&fixture.owner), Some(CAP_ORIGIN), None)
        .await;
    assert_eq!(consent.0, StatusCode::FORBIDDEN);
    assert_eq!(consent.2["error"], "ConsentRequired");
    assert_eq!(consent.1[header::CACHE_CONTROL], "private, no-store");
    assert!(consent.2.get("sceneKeys").is_none());

    fixture
        .store
        .revoke(&fixture.owner)
        .await
        .expect("revoke the browser session");
    let revoked = fixture
        .call(true, "GET", &path, Some(&fixture.owner), Some(CAP_ORIGIN), None)
        .await;
    assert_eq!(revoked.0, StatusCode::UNAUTHORIZED);
    assert_eq!(revoked.1[header::CACHE_CONTROL], "private, no-store");
    assert!(revoked.2.get("sceneKeys").is_none());
}

/// An unreadable session does not tell the AppView whether its reader still
/// belongs, even before the handler reaches the World authority.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn member_directory_session_database_outage_is_unavailable() {
    let fixture = CreationFixture::new().await;
    fixture.pool.close().await;
    let path = format!("at.motet.pilot.getMemberScenes?world={WORLD}");
    let unavailable = fixture
        .call(true, "GET", &path, Some(&fixture.owner), Some(CAP_ORIGIN), None)
        .await;
    assert_eq!(unavailable.0, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unavailable.1[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        unavailable.2,
        json!({"error":"Unavailable", "message":"The member directory is temporarily unavailable."})
    );
}

/// The exact directory grant never covers managing the World or a scene, and
/// a substituted audience or appended scope cannot install it.
#[test]
fn roster_consent_does_not_inherit_owner_or_scene_privileges() {
    let target = Target::Roster(members(WORLD).expect("World roster"));
    let requested = target.scope(&config(), SCOPE);
    assert!(
        requested
            .split_whitespace()
            .any(|scope| scope == format!("space:{MEMBERS}?authority={WORLD}&skey=self&action=read"))
    );
    let baseline = scope_set(SCOPE);
    let scopes = scope_set(&requested);
    assert!(baseline.is_subset(&scopes));
    assert_eq!(
        scopes.difference(&baseline).copied().collect::<Vec<_>>(),
        vec![format!("space:{MEMBERS}?authority={WORLD}&skey=self&action=read")]
    );
    assert!(!requested.contains(SCENE));
    for returned in [
        requested.replace(WORLD, "*"),
        format!("{requested} rpc:{OPEN_SCENE}?aud=*"),
    ] {
        assert!(!exact_grant(&returned, &requested));
    }
}
