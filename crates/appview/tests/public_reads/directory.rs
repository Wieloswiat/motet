//! Discovery and player labels must reflect public, currently visible records.

use std::sync::Arc;

use axum::http::StatusCode;
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use serde_json::json;

use super::{
    AUTHOR, POST, SCENE, SCENES, TIME, WORLD, admission, delete, inactive, ok, post, post_edit, post_value, profile,
    query, record, router_as, scene, scene_path, scene_value, setup_with, world,
};

const OTHER: &str = "did:plc:other";
const SEARCH: &str = "/xrpc/at.motet.pilot.searchWorlds";
const MINE: &str = "/xrpc/at.motet.pilot.listMyWorlds";

fn archive() -> Archive {
    Archive::new(Arc::new(InMemory::new()), "archive")
}

fn identity(did: &str, handle: &str) -> Event {
    Event::Identity {
        did: did.into(),
        handle: Some(handle.into()),
    }
}

/// Filter before paging, using only live public metadata. LIKE patterns could
/// turn punctuation into wildcards; joining arbitrary profiles would list players.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn search_pages_visible_worlds_and_matches_names_and_handles_literally() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    indexer
        .ingest(&[
            scene(SCENE),
            world(WORLD),
            profile(WORLD, 1, "name", "The 50%_Hall"),
            world(OTHER),
            identity(OTHER, "Hall.test"),
            world(AUTHOR),
            inactive(AUTHOR),
            identity("did:plc:player", "player.test"),
        ])
        .await
        .unwrap();
    let first = json!({"did": OTHER, "handle": "Hall.test"});
    let last = json!({"did": WORLD, "displayName": "The 50%_Hall"});
    assert_eq!(ok(&router, SEARCH).await, json!({"worlds": [first, last]}));
    assert_eq!(
        ok(&router, &format!("{SEARCH}?q=hALL&limit=1")).await,
        json!({"worlds": [first], "cursor": OTHER})
    );
    for params in ["q=hall&cursor=did:plc:other&limit=1", "q=%25_", "q=did:plc:world"] {
        assert_eq!(
            ok(&router, &format!("{SEARCH}?{params}")).await,
            json!({"worlds": [last]})
        );
    }
    assert_eq!(
        ok(&router, &format!("{SEARCH}?q=%40hall")).await,
        json!({"worlds": [first]})
    );
    for params in ["q=%00", "q=ok&q=bad", "cursor=bad", "limit=101"] {
        assert_eq!(
            query(&router, &format!("{SEARCH}?{params}")).await.0,
            StatusCode::BAD_REQUEST
        );
    }
}

/// A World cannot claim a player by naming them in a cast. An unadmitted
/// edit that changes Worlds must not move participation away from the pinned post.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_the_caller_sees_their_own_current_public_participation() {
    let (pool, _, mut indexer, router) = setup_with(archive()).await;
    let player = |did: &str| {
        router_as(
            &pool,
            Caller::AppviewSession {
                did: did.into(),
                handle: "player.test".into(),
            },
        )
    };
    let author = player(AUTHOR);
    let outsider = player(OTHER);
    indexer
        .ingest(&[
            scene(SCENE),
            record(OTHER, SCENES, SCENE, 1, "other", scene_value(SCENE)),
            post("p", 1, "original", post_value(WORLD, SCENE, "public")),
            admission("a", "p", "original", AUTHOR, SCENE, 0, 1),
            post_edit("p", 2, "pending", post_value(OTHER, SCENE, "unadmitted")),
        ])
        .await
        .unwrap();
    assert_eq!(query(&router, MINE).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        query(&outsider, &format!("{MINE}?actor={AUTHOR}")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(ok(&outsider, MINE).await, json!({"worlds": []}));
    assert_eq!(ok(&author, MINE).await, json!({"worlds": [{"did": WORLD}]}));

    indexer.ingest(&[delete(AUTHOR, POST, "p", 3)]).await.unwrap();
    assert_eq!(ok(&author, MINE).await, json!({"worlds": []}));
    indexer
        .ingest(&[
            post("q", 4, "new", post_value(WORLD, SCENE, "public again")),
            admission("b", "q", "new", AUTHOR, SCENE, 0, 2),
        ])
        .await
        .unwrap();
    assert_eq!(ok(&author, MINE).await, json!({"worlds": [{"did": WORLD}]}));
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ok(&author, MINE).await, json!({"worlds": []}));
    assert_eq!(ok(&router, SEARCH).await, json!({"worlds": [{"did": OTHER}]}));
}

/// Only the author's current public records may label a post. An inactive
/// account must not leave a link to a character sheet we no longer serve.
/// Joining old versions or accepting a post-supplied label would preserve a false name.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn author_labels_follow_the_author_but_the_admitted_did_never_changes() {
    const PROFILE: &str = "at.motet.pilot.profile";
    const CHARACTER: &str = "at.motet.pilot.character";
    const SHEET: &str = "3jzfcijpj2z2a";
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    let mut value = post_value(WORLD, SCENE, "first");
    value["authorName"] = json!("Spoof");
    value["character"] = json!(super::uri(AUTHOR, CHARACTER, SHEET));
    let profile = |rev, name: &str| {
        record(
            AUTHOR,
            PROFILE,
            "self",
            rev,
            name,
            json!({"$type": PROFILE, "createdAt": TIME, "displayName": name}),
        )
    };
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 1, "first", value),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
            identity(AUTHOR, "player.test"),
            profile(2, "Player"),
            record(
                AUTHOR,
                CHARACTER,
                SHEET,
                2,
                "sheet",
                json!({"$type": CHARACTER, "name": "Nell", "createdAt": TIME}),
            ),
        ])
        .await
        .unwrap();
    let read = async || ok(&router, &scene_path("")).await;
    let page = read().await;
    let first = &page["posts"][0];
    assert_eq!(first["author"], AUTHOR);
    assert_eq!(first["authorName"], "Player");
    assert_eq!(first["authorHandle"], "player.test");
    assert_eq!(first["characterName"], "Nell");
    for (changes, character) in [
        (
            &[identity(AUTHOR, "handle.invalid"), delete(AUTHOR, PROFILE, "self", 3)][..],
            Some("Nell"),
        ),
        (
            &[
                identity(AUTHOR, "player.test"),
                profile(4, "Restored"),
                inactive(AUTHOR),
            ][..],
            None,
        ),
    ] {
        indexer.ingest(changes).await.unwrap();
        let page = read().await;
        let post = &page["posts"][0];
        assert_eq!(post["author"], AUTHOR);
        assert!(post.get("authorName").is_none());
        assert!(post.get("authorHandle").is_none());
        assert_eq!(post["characterName"].as_str(), character);
    }
}
