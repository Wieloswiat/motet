use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use atproto_identity::key::{KeyType, generate_key};
use axum::Json;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use motet_appview::MIGRATOR;
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::{SessionRef, SessionStore};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{
    APPVIEW_DID, AUTHOR, Delays, Hold, OWNER, WORLD, delayed_world, delayed_world_with_key, json_response, pair,
    procedure, sign_token, switch_account,
};

pub(super) fn roster() -> Json<Value> {
    Json(json!({"status":"owner", "membersOnly":false, "members":[],
        "invitations":[{"member":OWNER,"revision":"invite-one"}]}))
}

pub(super) fn directory() -> Json<Value> {
    Json(json!({"actor":AUTHOR, "worlds":[{"did":WORLD, "status":"invited", "membersOnly":false}]}))
}

/// The saved session can outlive the account switch. Checking only its ID
/// would send stale invitations and expose the previous player's roster.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn switching_accounts_stops_membership_dispatch_and_withholds_late_replies() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let invite = json!({"actor":AUTHOR,"world":WORLD,"action":"invite","member":OWNER,"op":"invite"});
    let status = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    for (method, input) in [("membership", &invite), ("listMemberWorlds", &json!({}))] {
        let cookie = pair(&pool, &store, &endpoint).await;
        let request = procedure(&app, &cookie, method, input);
        let (code, _) = delays.token.during(request, switch_account(&app, &cookie)).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert_eq!(delays.posts.load(Ordering::SeqCst), 0);
    }
    for (method, input, hidden) in [("membership", &status, OWNER), ("listMemberWorlds", &json!({}), WORLD)] {
        let cookie = pair(&pool, &store, &endpoint).await;
        assert_eq!(procedure(&app, &cookie, method, input).await.0, StatusCode::OK);
        let request = procedure(&app, &cookie, method, input);
        let (code, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert!(!reply.to_string().contains(hidden));
    }
    // The World may have accepted the invitation. Do not tell the browser to discard its operation ID.
    let cookie = pair(&pool, &store, &endpoint).await;
    let request = procedure(&app, &cookie, "membership", &invite);
    let (code, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(!reply.to_string().contains(OWNER));
    task.abort();
}

enum Block {
    Cutoff,
    Session(SessionRef),
}

// Wait for the local check, not just the token or World response.
async fn during_lock<T>(
    pool: &sqlx::PgPool,
    after: &Hold,
    block: Block,
    request: impl Future<Output = T>,
    change: impl Future<Output = ()>,
) -> T {
    tokio::pin!(request);
    after.wait(&mut request).await;
    let mut tx = pool.begin().await.expect("begin the transaction holding the lock");
    match block {
        Block::Cutoff => {
            sqlx::query("LOCK TABLE service.public_post_cutoff IN ACCESS EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await
                .expect("hold the public cutoff");
        }
        Block::Session(session) => {
            sqlx::query("SELECT id FROM service.oauth_sessions WHERE id = $1 FOR UPDATE")
                .bind(session.as_bytes())
                .fetch_one(&mut *tx)
                .await
                .expect("hold only the original session");
        }
    }
    after.resume.notify_one();
    let waiting = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM pg_locks
             WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
        )
        .fetch_one(&mut *tx)
        .await
        .expect("check for a waiting request")
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(10), waiting) => {
            result.expect("request did not wait for the held lock");
        }
        _ = &mut request => panic!("the request ended before waiting for the lock"),
    }
    change.await;
    tx.rollback().await.expect("release the lock");
    request.await
}

/// Even the local visibility check can stall. Checking the account first
/// could send an invitation or disclose the previous account's roster.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn switching_while_checking_visibility_blocks_dispatch_and_release() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let invite = json!({"actor":AUTHOR,"world":WORLD,"action":"invite","member":OWNER,"op":"invite"});
    let status = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    for (hold, input, expected) in [(&delays.token, invite, 0), (&delays.world, status, 1)] {
        let cookie = pair(&pool, &store, &endpoint).await;
        let request = procedure(&app, &cookie, "membership", &input);
        let (code, reply) = during_lock(&pool, hold, Block::Cutoff, request, switch_account(&app, &cookie)).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert!(!reply.to_string().contains(OWNER));
        assert_eq!(delays.posts.load(Ordering::SeqCst), expected);
    }
    task.abort();
}

/// An invitation racing the owner's start check can block conversion.
/// Allow its public cleanup, not new grants, and only before actual Closing.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn pending_conversion_allows_only_explicit_public_roster_cleanup() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    sqlx::query("INSERT INTO service.public_post_cutoff(world,pending_start) VALUES ($1,'{}')")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    let status = json!({"actor":AUTHOR,"world":WORLD,"action":"status","membersOnly":false});
    let cancel = json!({"actor":AUTHOR,"world":WORLD,"action":"cancel","membersOnly":false,
        "revision":"invite-one","member":OWNER,"op":"stop"});
    for input in [&status, &cancel] {
        assert_eq!(procedure(&app, &cookie, "membership", input).await.0, StatusCode::OK);
    }
    for refused in [
        json!({"actor":AUTHOR,"world":WORLD,"action":"status"}),
        json!({"actor":AUTHOR,"world":WORLD,"action":"cancel","revision":"invite-one","member":OWNER,"op":"stop"}),
        json!({"actor":AUTHOR,"world":WORLD,"action":"invite","membersOnly":false,"member":OWNER,"op":"invite"}),
        json!({"actor":AUTHOR,"world":WORLD,"action":"accept","membersOnly":false,"revision":"invite-one","op":"join"}),
    ] {
        assert_eq!(
            procedure(&app, &cookie, "membership", &refused).await.0,
            StatusCode::NOT_FOUND
        );
    }
    sqlx::query("UPDATE service.public_post_cutoff SET started = '{}' WHERE world = $1")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    for input in [&status, &cancel] {
        assert_eq!(
            procedure(&app, &cookie, "membership", input).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(delays.posts.load(Ordering::SeqCst), 2);
    task.abort();
}

/// A stale public tab cannot recover a private roster. Even an invite that
/// reached the World before conversion must retain its uncertain operation ID.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn conversion_blocks_stale_membership_dispatch_and_withholds_pending_receipts() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let invite =
        json!({"actor":AUTHOR,"world":WORLD,"action":"invite","member":OWNER,"op":"invite","membersOnly":false});
    let read = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    let close = async {
        sqlx::query("INSERT INTO service.public_post_cutoff(world,started) VALUES ($1,'{}')")
            .bind(WORLD)
            .execute(&pool)
            .await
            .unwrap();
    };
    let request = procedure(&app, &cookie, "membership", &invite);
    let (code, reply) = delays.world.during(request, close).await;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(!reply.to_string().contains(OWNER));
    let mut private = invite.clone();
    private["membersOnly"] = true.into();
    for input in [read, invite, private] {
        let (code, response) = procedure(&app, &cookie, "membership", &input).await;
        assert_eq!(code, StatusCode::NOT_FOUND);
        assert!(!response.to_string().contains(OWNER));
    }
    assert_eq!(delays.posts.load(Ordering::SeqCst), 1);
    task.abort();
}

/// A refresh can remove access to just this audience. Checking any other
/// method (or only the cookie) would allow both dispatch and release.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn membership_reads_require_live_grants_even_for_public_worlds() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let status = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    for (method, input) in [("membership", &status), ("listMemberWorlds", &json!({}))] {
        let calls = delays.posts.load(Ordering::SeqCst);
        for (hold, expected) in [(&delays.token, calls), (&delays.world, calls + 1)] {
            let cookie = pair(&pool, &store, &endpoint).await;
            let narrow = async {
                let (author, _) = cookie.split_once('.').unwrap();
                let session = store.get_session::<Grant>(author).await.unwrap().unwrap();
                let renewed = store
                    .refresh(author, session.generation, |mut grant: Grant| async move {
                        grant.scope = grant.scope.replace(
                            &format!("rpc:at.motet.pilot.play.{method}?aud=*"),
                            &format!("rpc:at.motet.pilot.play.{method}?aud=did:web:another.test"),
                        );
                        Ok::<_, ()>(grant)
                    })
                    .await
                    .unwrap();
                assert!(renewed.is_some());
            };
            let request = procedure(&app, &cookie, method, input);
            let (code, reply) = hold.during(request, Box::pin(narrow)).await;
            assert_eq!(code, StatusCode::FORBIDDEN);
            assert_eq!(reply["error"], "OAuthSessionRequired");
            assert_eq!(delays.posts.load(Ordering::SeqCst), expected);
        }
    }
    task.abort();
}

fn delegated_status(token: &str, input: &Value) -> Request<Body> {
    Request::post("/xrpc/at.motet.pilot.membership")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(input.to_string()))
        .expect("build the delegated membership request")
}

/// The owner's conversion does not need the reader's session. Checking the
/// cutoff only before locking that session could release a stale roster.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn conversion_while_waiting_for_the_session_withholds_public_membership_status() {
    for delegated in [false, true] {
        let pool = motet_testkit::services::database().await;
        MIGRATOR.run(&pool).await.unwrap();
        let store = SessionStore::new(pool.clone(), [2; 32]);
        let delays = Arc::new(Delays::default());
        let key = generate_key(KeyType::K256Private).unwrap();
        let (app, endpoint, task) = delayed_world_with_key(&pool, &delays, key.clone()).await;
        let cookie = pair(&pool, &store, &endpoint).await;
        let (author, _) = cookie.split_once('.').unwrap();
        let session = SessionRef::from_cookie(author).unwrap();
        let status = async |input: &Value| {
            if delegated {
                let token = sign_token(&key, AUTHOR, APPVIEW_DID.into(), "at.motet.pilot.membership");
                json_response(app.clone().oneshot(delegated_status(&token, input)).await.unwrap()).await
            } else {
                procedure(&app, &cookie, "membership", input).await
            }
        };
        let implicit = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
        let cleanup = json!({"actor":AUTHOR,"world":WORLD,"action":"status","membersOnly":false});
        let pending = "INSERT INTO service.public_post_cutoff(world,pending_start) VALUES ($1,$2)";
        let closing = "UPDATE service.public_post_cutoff SET started = $2 WHERE world = $1";
        for (input, transition) in [(&implicit, pending), (&cleanup, closing)] {
            assert_eq!(status(input).await.0, StatusCode::OK);
            let convert = async {
                let change = sqlx::query(transition)
                    .bind(WORLD)
                    .bind(json!({"actor":OWNER,"op":"convert"}))
                    .execute(&pool)
                    .await
                    .unwrap();
                assert_eq!(change.rows_affected(), 1);
            };
            let request = during_lock(&pool, &delays.world, Block::Session(session), status(input), convert);
            let (code, reply) = tokio::time::timeout(Duration::from_secs(15), request)
                .await
                .expect("the owner can start conversion without the reader's session");
            assert_eq!(code, StatusCode::NOT_FOUND, "delegated: {delegated}, input: {input}");
            assert!(reply.get("status").is_none());
            assert!(!reply.to_string().contains(OWNER));
        }
        task.abort();
    }
}

/// The AppView can check a delegated request without spending the token
/// twice. A later sign-in cannot authorize a reply for a revoked session.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn delegated_membership_stays_with_the_original_grant() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let token = || sign_token(&key, AUTHOR, APPVIEW_DID.into(), "at.motet.pilot.membership");
    let first = token();
    let second = token();
    let (app, endpoint, task) = delayed_world_with_key(&pool, &delays, key).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let input = json!({"actor":AUTHOR,"world":WORLD,"action":"status"});
    let request = |token: &str| app.clone().oneshot(delegated_status(token, &input));
    assert_eq!(request(&first).await.unwrap().status(), StatusCode::OK);
    assert_eq!(request(&first).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let replace = async {
        let (author, _) = cookie.split_once('.').unwrap();
        store.revoke(author).await.unwrap();
        pair(&pool, &store, &endpoint).await;
    };
    let response = during_lock(&pool, &delays.world, Block::Cutoff, request(&second), Box::pin(replace))
        .await
        .unwrap();
    let (code, reply) = json_response(response).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(reply["error"], "OAuthSessionRequired");
    assert!(!reply.to_string().contains(OWNER));
    task.abort();
}
