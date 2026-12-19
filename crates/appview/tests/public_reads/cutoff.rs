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

    // Only the fixture advances past Closing. No owner operation enables this yet.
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
