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
        npc: None,
        roll_prompt: None,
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
        tools: draft.npc.is_some() || draft.roll_prompt.is_some(),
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

/// Replacing a request with the same dice or renaming an NPC must not
/// change an accepted post. The journal binds the bytes without keeping them.
#[test]
fn private_attempt_pins_both_scene_choices_without_keeping_the_card() {
    let input = json!({
        "body":PRIVATE_MARKER, "register":"in-character",
        "roll":{"count":1,"sides":20,"modifier":0}, "rollPrompt":"3k5c5oqqa2224",
        "npc":{"grant":"3k5c5oqqa2225", "author":"did:web:owner.example", "controller":AUTHOR,
               "name":"Moonlit falcon", "card":"3k5c5oqqa2226", "revision":"3k5c5oqqa2227"}
    });
    let original: Draft = serde_json::from_value(input.clone()).unwrap();
    let held = pin(&original, "2026-12-01T00:00:00Z", "3k5c5oqqa2223");
    let exact = held.record(&space(), &original).unwrap();
    assert_eq!(exact["npc"], input["npc"]);
    assert_eq!(exact["rollPrompt"], input["rollPrompt"]);
    let saved = serde_json::to_string(&held).unwrap();
    for private in [PRIVATE_MARKER, "Moonlit falcon", "3k5c5oqqa2224", "3k5c5oqqa2225"] {
        assert!(!saved.contains(private));
    }
    for path in ["/rollPrompt", "/npc/grant", "/npc/revision", "/npc/name"] {
        let mut next = input.clone();
        *next.pointer_mut(path).unwrap() = json!("3k5c5oqqa2232");
        let changed: Draft = serde_json::from_value(next).unwrap();
        assert!(held.record(&space(), &changed).is_err());
    }
    for key in ["rollPrompt", "npc"] {
        let mut next = input.clone();
        next.as_object_mut().unwrap().remove(key);
        let changed: Draft = serde_json::from_value(next).unwrap();
        assert!(held.record(&space(), &changed).is_err());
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

struct WorldHost(String);

#[async_trait::async_trait]
impl atproto_identity::traits::IdentityResolver for WorldHost {
    async fn resolve(&self, did: &str) -> anyhow::Result<atproto_identity::model::Document> {
        assert_eq!(did, WORLD);
        Ok(serde_json::from_value(json!({"id":WORLD, "service":[{
            "id":"#motet_tenor", "type":"MotetTenor", "serviceEndpoint":self.0,
        }]}))?)
    }
}

async fn posting_browser(provider: &str, tenor: &str, scope: &str) -> (State, HeaderMap, Caller) {
    use std::sync::Arc;

    use atproto_identity::traits::IdentityResolver;
    use axum::http::header;
    use motet_net::{Fetcher, Policy};

    use crate::auth::{Server, pds::Grant};
    use crate::writes::client::Client;

    const APP: &str = "https://app.example.test";
    const HOST: &str = "did:web:tenor.example.com";
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signing = keys.path().join("signing");
    let session = keys.path().join("session");
    std::fs::write(&signing, [1; 32]).unwrap();
    std::fs::write(&session, [2; 32]).unwrap();
    let fetcher = Fetcher::new(Policy::default().allow_private()).unwrap();
    let resolver: Arc<dyn IdentityResolver> = Arc::new(WorldHost(tenor.into()));
    let client = Arc::new(Client::new(fetcher.clone(), Arc::clone(&resolver), tenor, HOST).unwrap());
    let auth = Server::new(
        pool.clone(),
        APP.into(),
        provider.into(),
        &signing,
        &session,
        fetcher,
        resolver,
    )
    .unwrap()
    .with_private_consent(provider, HOST)
    .unwrap();
    let grant = Grant {
        did: AUTHOR.into(),
        handle: "person.example.test".into(),
        pds: provider.into(),
        issuer: provider.into(),
        token_endpoint: format!("{provider}/token"),
        revocation_endpoint: None,
        access_token: "fixture".into(),
        refresh_token: "fixture".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope: scope.into(),
        dpop_private_key: vec![1; 32],
    };
    let cookie = auth
        .members_world_seal()
        .create_session(&grant, Utc::now() + Duration::minutes(10))
        .await
        .unwrap();
    let caller = Caller::AppviewSession {
        did: grant.did,
        handle: grant.handle,
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::ORIGIN, APP.parse().unwrap());
    headers.insert(
        header::COOKIE,
        format!("__Host-motet_session={cookie}").parse().unwrap(),
    );
    headers.insert("x-motet-account", AUTHOR.parse().unwrap());
    (State { pool, auth, client }, headers, caller)
}

async fn service_token(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl axum::response::IntoResponse {
    use atproto_identity::key::{KeyType, generate_key};
    use atproto_oauth::jwt::{Claims, Header, JoseClaims, mint};

    let mut claims = Claims::new(JoseClaims {
        issuer: Some(AUTHOR.into()),
        audience: Some(params["aud"].clone()),
        issued_at: Some(u64::try_from(Utc::now().timestamp()).unwrap()),
        expiration: Some(params["exp"].parse().unwrap()),
        json_web_token_id: Some(Uuid::now_v7().to_string()),
        ..JoseClaims::default()
    });
    claims.private.insert("lxm".into(), params["lxm"].as_str().into());
    let key = generate_key(KeyType::K256Private).unwrap();
    let token = mint(&key, &Header::try_from(key.clone()).unwrap(), &claims).unwrap();
    ([("DPoP-Nonce", "fixture-nonce")], axum::Json(json!({"token":token})))
}

/// A private scene can close after admission. The journal must be able to
/// confirm publication without asking for the consumed prompt or resending prose.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn an_unconfirmed_private_prompt_can_recover_and_confirm_its_publication() {
    use axum::response::IntoResponse as _;
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use std::sync::{Arc, Mutex};

    let submissions = Arc::new(Mutex::new(Vec::new()));
    let received = Arc::clone(&submissions);
    let router = Router::new()
        .route("/xrpc/com.atproto.server.getServiceAuth", get(service_token))
        .route(
            "/xrpc/at.motet.pilot.play.getSceneControls",
            get(async || Json(json!({"setCast":false,"close":false,"sceneTools":true}))),
        )
        .route(
            "/xrpc/at.motet.pilot.play.sceneTools",
            post(async || StatusCode::FORBIDDEN),
        )
        .route(
            "/xrpc/at.motet.pilot.play.submitAdmission",
            post(move |Json(body): Json<Value>| {
                let received = Arc::clone(&received);
                async move {
                    let mut requests = received.lock().unwrap();
                    requests.push(body);
                    if requests.len() == 1 {
                        return StatusCode::BAD_GATEWAY.into_response();
                    }
                    Json(json!({"status":"admitted","epoch":1,"seq":5,"published":requests.len()==3})).into_response()
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let space = space();
    let base = format!("space:{}?authority={WORLD}&skey={}", space.space_type, space.space_key);
    let scope = format!(
        "atproto rpc:at.motet.pilot.play.getSceneControls?aud=* rpc:at.motet.pilot.play.sceneTools?aud=* \
        rpc:{SUBMIT}?aud=* {base}&action=read {base}&action=create&collection={POST}"
    );
    let (state, headers, caller) = posting_browser(&endpoint, &endpoint, &scope).await;
    let id = Uuid::now_v7();
    let request = Request::new(&state, &caller, &headers, id).await.unwrap();
    let binding = &request.binding;
    let target = request.tenor(&space).await.unwrap();
    let draft: Draft = serde_json::from_value(json!({"body":PRIVATE_MARKER,"register":"in-character",
        "roll":{"count":2,"sides":6,"modifier":0},"rollPrompt":"3k5c5oqqa2224"}))
    .unwrap();
    let pin = Pin::new(&space, 1, &target, &draft).unwrap();
    let uri = RecordUri::new(space.clone(), AUTHOR.into(), POST.into(), pin.rkey.clone());
    let expected = json!({"op":pin.op,"world":WORLD,"post":{"uri":uri.to_string(),"cid":pin.cid}});
    request.journal.accept(binding, id, pin).await.unwrap();
    let grant = state
        .auth
        .pds()
        .member_post_grant(binding.session, AUTHOR, &endpoint, &space)
        .await
        .unwrap();
    // Start at the boundary after the original Space write and reader check.
    let claim = request.journal.claim(binding, id).await.unwrap();
    request.progress(&claim, Progress::AwaitingAdmission).await.unwrap();
    request.journal.release(binding, id, claim).await.unwrap();
    for attempt in 1..=3 {
        let claim = request.journal.claim(binding, id).await.unwrap();
        let reply = request.admit(&claim, &grant, &space, &target).await;
        request.journal.release(binding, id, claim).await.unwrap();
        let saved = request.load().await.unwrap().progress;
        if attempt == 1 {
            assert!(reply.is_err());
            assert!(
                matches!(saved, Progress::AdmissionUnconfirmed),
                "{saved:?} after {reply:?}"
            );
        } else {
            assert!(reply.is_ok());
            assert!(matches!(saved, Progress::Admitted {epoch:1,seq:5,published} if published == (attempt==3)));
        }
    }
    server.abort();
    assert_eq!(*submissions.lock().unwrap(), vec![expected; 3]);
}

/// The account stays signed in after a switch. Checking its saved session ID
/// alone would dispatch a stale request and reveal its receipt to the wrong tab.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn changing_browser_during_author_check_stops_dispatch_without_erasing_earlier_uncertainty() {
    for previous_send in [false, true] {
        let (state, headers, caller) = posting_browser(PROVIDER, TENOR, "atproto").await;
        let id = Uuid::now_v7();
        let request = Request::new(&state, &caller, &headers, id).await.unwrap();
        let journal = &request.journal;
        let account = &request.binding;
        let pinned = pin(&draft(PRIVATE_MARKER), "2026-12-01T00:00:00Z", "3k5c5oqqa2223");
        journal.accept(account, id, pinned).await.unwrap();
        assert!(matches!(
            retry(&state, &caller, &headers, id).await,
            Ok(Progress::Prepared)
        ));
        if previous_send {
            let first = journal.claim(account, id).await.unwrap();
            request.before_create(&first, async { Ok(()) }).await.unwrap();
            journal.release(account, id, first).await.unwrap();
        }
        let claim = journal.claim(account, id).await.unwrap();
        assert!(matches!(
            request.before_create(&claim, async { Err(XrpcError::NotFound) }).await,
            Err(XrpcError::NotFound)
        ));
        let held = status(&state, &caller, &headers, id).await.unwrap();
        assert!(matches!(
            (previous_send, &held),
            (true, Progress::WriteUnconfirmed) | (false, Progress::Prepared)
        ));
        let switch = async {
            // Rotate the browser binding without expiring the original session.
            sqlx::query("UPDATE service.oauth_sessions SET browser_binding = $2 WHERE id = $1")
                .bind(account.session.as_bytes())
                .bind([7_u8; 32].as_slice())
                .execute(&state.pool)
                .await
                .unwrap();
            Ok(())
        };
        assert!(matches!(
            request.before_create(&claim, switch).await,
            Err(XrpcError::AuthRequired)
        ));
        assert!(matches!(request.release(held).await, Err(XrpcError::AuthRequired)));
        let saved = request.load().await.unwrap();
        assert!(matches!(
            (previous_send, saved.progress),
            (true, Progress::WriteUnconfirmed) | (false, Progress::Prepared)
        ));
    }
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
    // Allow only the routing and reconciliation fields. Counting keys alone
    // would miss a private value that took the place of an existing field.
    assert!(pin.keys().all(|key| matches!(
        key.as_str(),
        "space" | "generation" | "tenor" | "rkey" | "cid" | "created_at" | "register" | "tools" | "op"
    )));
    assert_eq!(pin.get("tools"), Some(&Value::Bool(false)));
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
