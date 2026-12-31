//! A World may stop serving scene history without rewriting the public archive.

use atproto_dasl::compute_cid_from_json;
use atproto_record::tid::Tid;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use motet_appview::event::Event;
use motet_appview::outbox::cutoff::{CloseResult, StartedClosing, close};
use motet_appview::projection;
use motet_rules::Did;
use serde_json::json;
use tower::ServiceExt as _;

use super::{
    ADMISSION, AUTHOR, CLOSING, POST, SCENE, SCENES, TIME, WORLD, admission, domain_views, ok, post, post_edit,
    post_value, query, record, scene, scene_path, setup, uri, version, world,
};

const OTHER: &str = "did:plc:other";
const LIST: &str = "/xrpc/at.motet.pilot.listScenes?actor=world.test&limit=1";

fn history() -> Vec<Event> {
    vec![
        Event::Identity {
            did: WORLD.into(),
            handle: Some("world.test".into()),
        },
        world(WORLD),
        world(OTHER),
        scene(SCENE),
        scene("second"),
        post("p", 1, "old", post_value(WORLD, SCENE, "formerly public")),
        admission("a", "p", "old", AUTHOR, SCENE, 0, 1),
        post_edit("p", 2, "new", post_value(OTHER, SCENE, "still public")),
        post("q", 3, "pending", post_value(WORLD, SCENE, "not admitted")),
        record(
            WORLD,
            CLOSING,
            "c",
            5,
            "close",
            json!({
                "$type": CLOSING, "scene": SCENE, "place": {"epoch": 0, "seq": 2},
                "admission": {"uri": uri(WORLD, ADMISSION, "b"), "cid": "admit-b"},
                "post": {"uri": uri(AUTHOR, POST, "b"), "cid": "closed"}, "createdAt": TIME
            }),
        ),
    ]
}

/// Closing alone leaves history readable. After the read barrier, neither a
/// bookmark nor an exact CID can bypass it. Checking the current record's World
/// would expose the older admitted post when its author edits the same URI.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn read_cutoff_hides_only_the_restricted_world_even_after_rebuild() {
    let (pool, archive, mut indexer, router) = setup().await;
    indexer.ingest(&history()).await.expect("public history");
    let views = domain_views(&pool).await;
    let receipt = StartedClosing {
        world: Did::new(WORLD),
        actor: Did::new(AUTHOR),
        op: Tid::new().to_string(),
        expected_revision: 0,
        revision: 1,
        initial_public_cid: compute_cid_from_json(&json!({"did": WORLD})).unwrap(),
        initial_public_data: compute_cid_from_json(&json!({"scene": SCENE})).unwrap(),
        initial_public_rev: Tid::new(),
        publication_before: 0,
    };
    assert_eq!(close(&pool, &receipt).await.unwrap(), CloseResult::Closed);
    let bookmark = scene_path("&cursor=0:0");
    assert_eq!(
        ok(&router, &bookmark).await["posts"][0]["value"]["body"],
        "formerly public"
    );
    assert_eq!(ok(&router, LIST).await["cursor"], SCENE);
    let paths = [
        bookmark,
        version(WORLD, SCENES, SCENE, "scene-room"),
        version(WORLD, ADMISSION, "a", "admit-a"),
        version(WORLD, CLOSING, "c", "close"),
        version(AUTHOR, POST, "p", "old"),
        version(AUTHOR, POST, "q", "pending"),
    ];
    for path in paths.iter().map(String::as_str).chain([LIST]) {
        let response = router
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store", "{path}");
    }

    // Simulate the read barrier independently of the tenor handoff.
    sqlx::query("UPDATE service.public_post_cutoff SET reads_restricted = true WHERE world = $1")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    let check = async || {
        assert_eq!(ok(&router, LIST).await, json!({"scenes": []}));
        let missing = query(&router, &version(AUTHOR, POST, "p", "unknown")).await;
        assert_eq!(missing.0, StatusCode::NOT_FOUND);
        for path in &paths {
            assert_eq!(query(&router, path).await, missing, "{path}");
        }
        let other = ok(&router, &version(AUTHOR, POST, "p", "new")).await;
        assert_eq!(other["value"]["body"], "still public");
        assert_eq!(
            ok(&router, "/xrpc/at.motet.pilot.getWorld?actor=world.test").await["did"],
            WORLD
        );
        assert_eq!(domain_views(&pool).await, views, "history remains available internally");
    };
    check().await;
    projection::rebuild(&pool, &archive).await.expect("offline rebuild");
    check().await;
}

/// Editing a post into another World must not make a reply to the old pin
/// public. Filtering by URI alone would hide the new conversation too.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_reply_cannot_carry_a_restricted_pin_through_another_public_world() {
    let archive =
        motet_appview::archive::Archive::new(std::sync::Arc::new(object_store::memory::InMemory::new()), "archive");
    let (pool, archive, mut indexer, router) = super::setup_with(archive).await;
    let answer = |cid: &str| {
        let mut value = post_value(WORLD, SCENE, "Answer");
        value["reply"] = json!({"uri": uri(AUTHOR, POST, "p"), "cid": cid});
        value
    };
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 1, "old", post_value(OTHER, SCENE, "Old")),
            post_edit("p", 2, "current", post_value(WORLD, SCENE, "Question")),
            admission("a", "p", "current", AUTHOR, SCENE, 0, 1),
            post("q", 3, "copied", answer("old")),
            admission("b", "q", "copied", AUTHOR, SCENE, 0, 2),
            post("r", 4, "allowed", answer("current")),
            admission("c", "r", "allowed", AUTHOR, SCENE, 0, 3),
        ])
        .await
        .unwrap();
    let copied = version(AUTHOR, POST, "q", "copied");
    let visible = version(AUTHOR, POST, "r", "allowed");
    let search = "/xrpc/at.motet.pilot.search?kind=posts&q=Answer";
    assert_eq!(ok(&router, &copied).await["value"], answer("old"));
    assert_eq!(ok(&router, search).await["hits"].as_array().unwrap().len(), 2);
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started,reads_restricted) VALUES ($1,'{}',true)")
        .bind(OTHER)
        .execute(&pool)
        .await
        .unwrap();
    let check = async || {
        assert_eq!(query(&router, &copied).await.0, StatusCode::NOT_FOUND);
        assert_eq!(ok(&router, &visible).await["value"], answer("current"));
        let page = ok(&router, &scene_path("&cursor=0:1&limit=1")).await;
        assert_eq!(page["posts"][0]["cid"], "allowed");
        assert!(page.get("cursor").is_none());
        let hits = ok(&router, search).await;
        assert_eq!(hits["hits"].as_array().unwrap().len(), 1);
        assert_eq!(hits["hits"][0]["uri"], uri(AUTHOR, POST, "r"));
    };
    check().await;
    projection::rebuild(&pool, &archive).await.unwrap();
    check().await;
}
