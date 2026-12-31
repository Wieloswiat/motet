use std::sync::Arc;
use std::sync::atomic::Ordering;

use atproto_identity::key::{KeyType, generate_key};
use axum::Json;
use axum::http::StatusCode;
use motet_appview::MIGRATOR;
use motet_appview::auth::store::SessionStore;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{
    Delays, WORLD, delayed_world, delayed_world_with_key, delegated_procedure, json_response, narrow_rpc, pair,
    procedure, single_account, successful_procedure, switch_account,
};

pub(super) const RESERVE: &str = "at.motet.pilot.tenor.reserveWorld";
pub(super) const CREATE: &str = "at.motet.pilot.tenor.createWorld";
const HANDLE: &str = "watch.worlds.example";
const RESERVATION: &str = "watch-reservation";
const SIGNING_BYTES: &str = "d2F0Y2g";

fn begin() -> Value {
    json!({
        "op":"reserve-watch", "name":"The Watch", "handle":HANDLE, "visibility":"public",
        "rotationKey":"did:key:zDnaeSbd3s5PNNoJoBUfsEB1zTsEgkmamvMsSoRgUhpCo8gin"
    })
}

fn finish() -> Value {
    json!({"reservation":RESERVATION,"signedOperation":{"type":"plc_operation","prev":null,"sig":"watch-signature"}})
}

pub(super) fn reserve(input: &Value) -> Json<Value> {
    let mut expected = begin();
    expected
        .as_object_mut()
        .expect("the reservation input is an object")
        .insert("tenorRotationKey".into(), false.into());
    assert_eq!(
        input, &expected,
        "retry the original operation without delegating recovery"
    );
    Json(json!({
        "reservation":RESERVATION, "operation":{"type":"plc_operation", "prev":null},
        "signingBytes":SIGNING_BYTES, "expiresAt":4_102_444_800_u64
    }))
}

pub(super) fn create(input: &Value) -> Json<Value> {
    assert_eq!(input, &finish(), "retry the same signed genesis");
    Json(json!({"did":WORLD, "handle":HANDLE}))
}

#[track_caller]
fn assert_uncertain(status: StatusCode, reply: &Value) {
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{reply}");
    assert_eq!(reply["error"], "UpstreamFailure");
    let body = reply.to_string();
    for detail in [RESERVATION, SIGNING_BYTES, "plc_operation", WORLD, HANDLE] {
        assert!(!body.contains(detail), "{reply}");
    }
}

/// The saved login can still mint a valid token after switching. Checking only
/// that token would publish for the old owner or hand signing bytes to the new one.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn public_world_creation_requires_the_selected_account_and_current_tenor_grant() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    for (method, rpc, input) in [("beginWorld", RESERVE, begin()), ("finishWorld", CREATE, finish())] {
        let posts = delays.posts.load(Ordering::SeqCst);
        let cookie = pair(&pool, &store, &endpoint).await;
        let request = procedure(&app, &cookie, method, &input);
        let (status, reply) = delays.token.during(request, switch_account(&app, &cookie)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method}: {reply}");
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts);

        let cookie = pair(&pool, &store, &endpoint).await;
        let (author, _) = cookie.split_once('.').unwrap();
        let request = procedure(&app, &cookie, method, &input);
        let (status, reply) = delays
            .token
            .during(request, Box::pin(narrow_rpc(&store, author, rpc)))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method}: {reply}");
        assert_eq!(reply["error"], "OAuthSessionRequired");
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts);

        let cookie = pair(&pool, &store, &endpoint).await;
        let (author, _) = cookie.split_once('.').unwrap();
        let request = procedure(&app, &cookie, method, &input);
        let (status, reply) = delays
            .world
            .during(request, Box::pin(narrow_rpc(&store, author, rpc)))
            .await;
        assert_uncertain(status, &reply);
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts + 1);

        let cookie = pair(&pool, &store, &endpoint).await;
        let request = procedure(&app, &cookie, method, &input);
        let (status, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
        assert_uncertain(status, &reply);
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts + 2);

        let cookie = pair(&pool, &store, &endpoint).await;
        successful_procedure(&app, &cookie, method, &input).await;
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts + 3);
    }
    task.abort();
}

/// Looking up the DID again could spend a new login's grant on the revoked
/// caller's request. Spending its token at each check would reject even a fresh call.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn delegated_world_creation_cannot_borrow_a_replacement_login() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let key = generate_key(KeyType::K256Private).unwrap();
    let (app, endpoint, task) = delayed_world_with_key(&pool, &delays, key.clone()).await;
    let mut author = single_account(&store, &endpoint).await;
    for (method, input) in [("beginWorld", begin()), ("finishWorld", finish())] {
        let submit = || app.clone().oneshot(delegated_procedure(&key, method, &input));
        let posts = delays.posts.load(Ordering::SeqCst);
        for (hold, expected) in [(&delays.token, posts), (&delays.world, posts + 1)] {
            let replace = async {
                store.revoke(&author).await.unwrap();
                author = single_account(&store, &endpoint).await;
            };
            let response = hold.during(submit(), Box::pin(replace)).await.unwrap();
            let (status, reply) = json_response(response).await;
            if expected == posts {
                assert_eq!(status, StatusCode::FORBIDDEN, "{method}: {reply}");
                assert_eq!(reply["error"], "OAuthSessionRequired");
            } else {
                assert_uncertain(status, &reply);
            }
            assert_eq!(delays.posts.load(Ordering::SeqCst), expected);
        }
        assert_eq!(submit().await.unwrap().status(), StatusCode::OK);
        assert_eq!(delays.posts.load(Ordering::SeqCst), posts + 2);
    }
    task.abort();
}
