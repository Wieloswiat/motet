use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use atproto_identity::key::{KeyData, KeyType, generate_key};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use motet_appview::auth::store::SessionStore;
use motet_appview::{MIGRATOR, api};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use tower::ServiceExt as _;

use super::{
    APPVIEW_DID, AUTHOR, Delays, Hold, OWNER, SCENE, WORLD, delayed_world, delayed_world_with_router,
    delegated_procedure, json_response, narrow_rpc, pair, procedure, sign_token, single_account, switch_account,
};

/// The saved account still has a valid grant after switching. A stale page
/// must neither query as that player nor receive their management controls.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn scene_permissions_stay_with_the_displayed_account() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    for (hold, expected) in [(&delays.controls_token, 0), (&delays.controls, 1)] {
        let cookie = pair(&pool, &store, &endpoint).await;
        let request = Request::get(format!("/xrpc/at.motet.pilot.getSceneControls?world={WORLD}"))
            .header(header::COOKIE, format!("__Host-motet_session={cookie}"))
            .header("X-Motet-Account", AUTHOR)
            .body(Body::empty())
            .unwrap();
        let response = hold
            .during(app.clone().oneshot(request), switch_account(&app, &cookie))
            .await
            .unwrap();
        let (code, reply) = json_response(response).await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert!(reply.get("setCast").is_none());
        assert_eq!(delays.queries.load(Ordering::SeqCst), expected);
    }
    task.abort();
}

fn served(state: Arc<api::State>, authenticate: motet_xrpc::server::Authenticate) -> axum::Router {
    api::served_router(
        state,
        authenticate,
        motet_xrpc::limits::Limits::new(4, 1, Duration::from_secs(30), None),
        None,
        "/unused".into(),
        None,
        Arc::new(motet_appview::moderation::Moderators::new(OWNER).expect("report reviewer")),
    )
    .expect("served AppView router")
}

fn delegated_request(key: &KeyData, method: &str, op: &str) -> Request<Body> {
    if method == "getSceneControls" {
        let nsid = format!("at.motet.pilot.{method}");
        let token = sign_token(key, AUTHOR, APPVIEW_DID.into(), &nsid);
        return Request::get(format!("/xrpc/{nsid}?world={WORLD}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("build the delegated scene controls request");
    }
    let body = if method == "openScene" {
        json!({"world":WORLD,"op":op,"title":"Watch"})
    } else {
        json!({
            "world": WORLD, "op": op, "scene": SCENE, "cast": [AUTHOR], "moveTo": {"arc":""},
            "swapRecord": atproto_dasl::cid::compute_cid(b"before").to_string()
        })
    };
    delegated_procedure(key, method, &body)
}

/// A new login must not authorize work for a revoked delegation. Spending
/// the caller's single-use token at each check would also break valid calls.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn delegated_scenes_use_the_original_grant_on_both_sides_of_dispatch() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let (app, endpoint, task) = delayed_world_with_router(&pool, &delays, key.clone(), served).await;
    let open = "openScene";
    let edit = "setSceneCast";
    let submit = |method: &str, op: &str| app.clone().oneshot(delegated_request(&key, method, op));
    let mut cookie = pair(&pool, &store, &endpoint).await;
    for (method, hold, op, status, queries, posts) in [
        (open, &delays.token, "early", StatusCode::FORBIDDEN, 0, 0),
        (open, &delays.world, "late", StatusCode::BAD_GATEWAY, 0, 1),
        (edit, &delays.controls_token, "support", StatusCode::FORBIDDEN, 0, 1),
        (edit, &delays.controls, "lookup", StatusCode::FORBIDDEN, 1, 1),
        (edit, &delays.token, "dispatch", StatusCode::FORBIDDEN, 2, 1),
        (edit, &delays.world, "receipt", StatusCode::BAD_GATEWAY, 3, 2),
    ] {
        let replace = async {
            let (author, _) = cookie.split_once('.').unwrap();
            store.revoke(author).await.unwrap();
            cookie = pair(&pool, &store, &endpoint).await;
        };
        let response = hold.during(submit(method, op), Box::pin(replace)).await.unwrap();
        let (code, reply) = json_response(response).await;
        assert_eq!(code, status, "{reply}");
        assert!(!reply.to_string().contains(SCENE));
        assert_eq!(delays.queries.load(Ordering::SeqCst), queries);
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts);
    }
    assert_eq!(submit(open, "current").await.unwrap().status(), StatusCode::OK);
    assert_eq!(submit(edit, "receipt").await.unwrap().status(), StatusCode::OK);
    task.abort();
}

async fn begin_restriction(pool: &PgPool) -> Transaction<'static, Postgres> {
    let mut tx = pool.begin().await.expect("begin the visibility change");
    sqlx::query("UPDATE service.public_read_epoch SET epoch = epoch + 1")
        .execute(&mut *tx)
        .await
        .expect("advance the public read epoch");
    tx
}

async fn commit_restriction(mut tx: Transaction<'_, Postgres>, world: &str) {
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started,reads_restricted) VALUES ($1,'{}',true)")
        .bind(world)
        .execute(&mut *tx)
        .await
        .expect("restrict public reads for the World");
    tx.commit().await.expect("commit the visibility change");
}

// Start the conversion only after the World accepts the call. Wait for the
// last visibility check, not just for HTTP, before changing the grant.
async fn hold_release(
    pool: &PgPool,
    after: &Hold,
    mut request: Pin<&mut impl Future>,
) -> Transaction<'static, Postgres> {
    after.wait(request.as_mut()).await;
    let mut tx = begin_restriction(pool).await;
    after.resume.notify_one();
    let waiting = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM pg_locks
             WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
        )
        .fetch_one(&mut *tx)
        .await
        .expect("check for a request waiting on the read epoch")
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(10), waiting) => result.expect("wait for the read epoch"),
        _ = request => panic!("the request ended before waiting for the read epoch"),
    }
    tx
}

async fn narrow(store: &SessionStore, author: &str, method: &str) {
    narrow_rpc(store, author, &format!("at.motet.pilot.play.{method}")).await;
}

#[track_caller]
fn assert_no_receipt(reply: &Value) {
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(!reply.to_string().contains(SCENE));
    for key in ["scene", "uri", "cid"] {
        assert!(reply.get(key).is_none(), "{reply}");
    }
}

#[track_caller]
fn assert_no_controls(reply: &Value) {
    assert_eq!(reply["error"], "OAuthSessionRequired");
    for key in ["setCast", "close", "characterCast", "orderedTurns", "moveScene"] {
        assert!(reply.get(key).is_none(), "{reply}");
    }
}

#[derive(Debug)]
enum GrantChange {
    Keep,
    Narrow,
    Replace,
}

/// Even a rolled-back conversion can outlast the caller's grant. Checking
/// only the epoch or looking up the newest login would leak a late reply.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn delegated_scene_replies_require_the_original_grant_after_waiting_for_visibility() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let (app, endpoint, task) = delayed_world_with_router(&pool, &delays, key.clone(), served).await;
    for method in ["getSceneControls", "openScene", "setSceneCast"] {
        let read = method == "getSceneControls";
        let hold = if read { &delays.controls } else { &delays.world };
        let mut author = single_account(&store, &endpoint).await;
        for change in [GrantChange::Keep, GrantChange::Replace, GrantChange::Narrow] {
            let posts = delays.posts.load(Ordering::SeqCst);
            let queries = delays.queries.load(Ordering::SeqCst);
            let request = app.clone().oneshot(delegated_request(&key, method, "receipt"));
            tokio::pin!(request);
            let tx = hold_release(&pool, hold, request.as_mut()).await;
            match change {
                GrantChange::Keep => (),
                GrantChange::Narrow => narrow(&store, &author, method).await,
                GrantChange::Replace => {
                    store.revoke(&author).await.unwrap();
                    author = single_account(&store, &endpoint).await;
                }
            }
            tx.rollback().await.unwrap();
            let (code, reply) = json_response(request.await.unwrap()).await;
            if matches!(change, GrantChange::Keep) {
                assert_eq!(code, StatusCode::OK, "{method}: {reply}");
                assert!(reply.get(if read { "setCast" } else { "uri" }).is_some());
            } else if read {
                assert_eq!(code, StatusCode::FORBIDDEN, "{change:?}: {reply}");
                assert_no_controls(&reply);
            } else {
                assert_eq!(code, StatusCode::BAD_GATEWAY, "{method} {change:?}: {reply}");
                assert_no_receipt(&reply);
            }
            assert_eq!(delays.posts.load(Ordering::SeqCst), posts + usize::from(!read));
            assert_eq!(
                delays.queries.load(Ordering::SeqCst),
                queries + usize::from(method != "openScene")
            );
        }
        store.revoke(&author).await.unwrap();
    }
    task.abort();
}

/// A legacy single-account cookie can stay valid while the provider drops
/// a method. Checking only the cookie would release the controls or receipt.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_single_account_browser_still_needs_the_scene_grant_at_release() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let (app, endpoint, task) = delayed_world_with_router(&pool, &delays, key, served).await;
    let cookie = single_account(&store, &endpoint).await;
    let controls = Request::get(format!("/xrpc/at.motet.pilot.getSceneControls?world={WORLD}"))
        .header(header::COOKIE, format!("__Host-motet_session={cookie}"))
        .body(Body::empty())
        .unwrap();
    let request = app.clone().oneshot(controls);
    tokio::pin!(request);
    let tx = hold_release(&pool, &delays.controls, request.as_mut()).await;
    narrow(&store, &cookie, "getSceneControls").await;
    tx.rollback().await.unwrap();
    let (code, reply) = json_response(request.await.unwrap()).await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{reply}");
    assert_no_controls(&reply);
    assert_eq!(delays.queries.load(Ordering::SeqCst), 1);

    let input = json!({"world":WORLD,"op":"free","title":"Watch"});
    let open = procedure(&app, &cookie, "openScene", &input);
    tokio::pin!(open);
    let tx = hold_release(&pool, &delays.world, open.as_mut()).await;
    narrow(&store, &cookie, "openScene").await;
    tx.rollback().await.unwrap();
    let (code, reply) = open.await;
    assert_eq!(code, StatusCode::BAD_GATEWAY, "{reply}");
    assert_no_receipt(&reply);
    assert_eq!(delays.posts.load(Ordering::SeqCst), 1);
    task.abort();
}

/// A global epoch check would discard a valid receipt for a different
/// World's conversion. Skipping the check would disclose a restricted scene.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_restricting_the_affected_world_withholds_a_scene_receipt() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let (app, endpoint, task) = delayed_world_with_router(&pool, &delays, key.clone(), served).await;
    single_account(&store, &endpoint).await;
    let open = |op| app.clone().oneshot(delegated_request(&key, "openScene", op));
    for (world, op) in [("did:web:other.example", "first"), (WORLD, "second")] {
        let request = open(op);
        tokio::pin!(request);
        let tx = hold_release(&pool, &delays.world, request.as_mut()).await;
        commit_restriction(tx, world).await;
        let (code, reply) = json_response(request.await.unwrap()).await;
        if world == WORLD {
            assert_eq!(code, StatusCode::BAD_GATEWAY, "{reply}");
            assert_no_receipt(&reply);
        } else {
            assert_eq!(code, StatusCode::OK, "{reply}");
            assert_eq!(reply["scene"], SCENE);
        }
    }
    assert_eq!(open("second").await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(delays.posts.load(Ordering::SeqCst), 2);
    task.abort();
}

/// Returning a normal refusal for a committed scene would tell the browser
/// to discard its operation and risk opening a second copy.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn losing_public_read_access_after_open_preserves_the_uncertain_operation() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let input = json!({"world":WORLD,"op":"late","title":"Watch"});
    let open = || procedure(&app, &cookie, "openScene", &input);
    let restrict = async { commit_restriction(begin_restriction(&pool).await, WORLD).await };
    let (status, reply) = delays.world.during(open(), Box::pin(restrict)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_no_receipt(&reply);
    assert_eq!(open().await.0, StatusCode::NOT_FOUND);
    let change = json!({
        "world": WORLD, "op":"move", "scene":SCENE, "cast":[AUTHOR], "moveTo":{"arc":""},
        "swapRecord":atproto_dasl::cid::compute_cid(b"scene").to_string()
    });
    let (status, _) = procedure(&app, &cookie, "setSceneCast", &change).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(delays.queries.load(Ordering::SeqCst), 0);
    assert_eq!(delays.posts.load(Ordering::SeqCst), 1);
    task.abort();
}
