use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::http::StatusCode;
use motet_appview::MIGRATOR;
use motet_appview::auth::pds::Grant;
use motet_appview::auth::store::SessionStore;
use serde_json::{Value, json};

use super::{AUTHOR, Delays, OWNER, WORLD, delayed_world, pair, procedure, switch_account};

pub(super) fn journal() -> Json<Value> {
    Json(json!({
        "world": WORLD, "actor": AUTHOR, "membersOnly": false, "audience": "members",
        "archived":false, "lore":false, "scenes":false, "entries":[{
            "id":"3jzfcijpj2z2a", "revision":"3jzfcijpj2z2a", "author":AUTHOR, "attendance":[],
            "content":{"kind":"journal", "title":"The key", "body":"High tide", "links":[]}
        }]
    }))
}

/// The saved session can outlive a switch or lose the grant for this
/// World alone. A token issued just before that change is not enough.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_current_account_can_send_a_campaign_change() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let mut create = json!({
        "world":WORLD, "actor":OWNER, "membersOnly":false, "audience":"members", "action":"create", "op":"add",
        "content":{"kind":"journal", "title":"The key", "body":"High tide", "links":[]}
    });
    assert_eq!(
        procedure(&app, &cookie, "campaign", &create).await.0,
        StatusCode::FORBIDDEN
    );
    create["actor"] = json!(AUTHOR);
    create["membersOnly"] = json!(true);
    assert_eq!(
        procedure(&app, &cookie, "campaign", &create).await.0,
        StatusCode::NOT_FOUND
    );
    create["membersOnly"] = json!(false);
    let narrow = async {
        let (author, _) = cookie.split_once('.').unwrap();
        let session = store.get_session::<Grant>(author).await.unwrap().unwrap();
        let renewed = store
            .refresh(author, session.generation, |mut grant: Grant| async move {
                grant.scope = grant.scope.replace(
                    "rpc:at.motet.pilot.play.campaign?aud=*",
                    "rpc:at.motet.pilot.play.campaign?aud=did:web:another.test%23motet_tenor",
                );
                Ok::<_, ()>(grant)
            })
            .await
            .unwrap();
        assert!(renewed.is_some());
    };
    let request = procedure(&app, &cookie, "campaign", &create);
    let (status, reply) = delays.token.during(request, Box::pin(narrow)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(reply["error"], "OAuthSessionRequired");

    let cookie = pair(&pool, &store, &endpoint).await;
    let request = procedure(&app, &cookie, "campaign", &create);
    let (status, _) = delays.token.during(request, switch_account(&app, &cookie)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(delays.posts.load(Ordering::SeqCst), 0);

    let cookie = pair(&pool, &store, &endpoint).await;
    let request = procedure(&app, &cookie, "campaign", &create);
    let (status, reply) = delays.world.during(request, switch_account(&app, &cookie)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(reply["error"], "UpstreamFailure");
    assert!(!reply.to_string().contains("High tide"));
    task.abort();
}

/// A World may start closing after it releases a page. Checking the
/// cutoff only before dispatch would still release that page to the browser.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_visibility_change_withholds_the_in_flight_page_and_stops_further_dispatch() {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [2; 32]);
    let delays = Arc::new(Delays::default());
    let (app, endpoint, task) = delayed_world(&pool, &delays).await;
    let cookie = pair(&pool, &store, &endpoint).await;
    let list = json!({"world":WORLD,"actor":AUTHOR,"membersOnly":false,"audience":"members","action":"list"});
    let request = || procedure(&app, &cookie, "campaign", &list);
    assert_eq!(request().await.0, StatusCode::OK);
    let close = async {
        sqlx::query("INSERT INTO service.public_post_cutoff(world,started) VALUES ($1,'{}')")
            .bind(WORLD)
            .execute(&pool)
            .await
            .unwrap();
    };
    let (status, reply) = delays.world.during(request(), close).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!reply.to_string().contains("High tide"));
    let calls = delays.posts.load(Ordering::SeqCst);
    assert_eq!(request().await.0, StatusCode::NOT_FOUND);
    assert_eq!(delays.posts.load(Ordering::SeqCst), calls);
    task.abort();
}
