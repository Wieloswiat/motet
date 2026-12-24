use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use motet_appview::projection;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{TIME, WORLD, delete, inactive, ok, profile, query, record, setup_with, uri, version, world};

const PAGE: &str = "at.motet.pilot.page";
const ROOT: &str = "3jzfcijpj2z2a";
const LEAF: &str = "3jzfcijpj2z2b";
const SEARCH: &str = "/xrpc/at.motet.pilot.search?kind=lore";

fn archive() -> Archive {
    Archive::new(Arc::new(InMemory::new()), "archive")
}

fn read(params: &str) -> String {
    format!("/xrpc/at.motet.pilot.getLore?world={WORLD}{params}")
}

fn content(title: &str, body: &str) -> Value {
    json!({"$type":PAGE,"revision":ROOT,"updatedAt":TIME,
        "content":{"title":title,"body":body,"links":[],"info":[]}})
}

fn cid(value: &Value) -> String {
    atproto_dasl::compute_cid_from_json(value)
        .expect("valid Lore page")
        .to_string()
}

fn page(key: &str, rev: u32, value: Value) -> Event {
    record(WORLD, PAGE, key, rev, &cid(&value), value)
}

/// The latest version wins regardless of delivery order. A historical pin
/// cannot open another page or resurrect prose after deletion and rebuild.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn version_bookmarks_require_the_same_live_page() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    let initial = content("Earlier", "The previous occupant");
    let old = cid(&initial);
    let mut latest = content("Keep", "The new custodian");
    latest["content"]["parent"] = ROOT.into();
    latest["content"]["links"] = json!([ROOT]);
    let new = cid(&latest);
    indexer
        .ingest(&[
            world(WORLD),
            profile(WORLD, 1, "name", "Haven"),
            page(ROOT, 2, content("Buildings", "")),
            page(LEAF, 4, latest),
            page(LEAF, 3, initial),
        ])
        .await
        .unwrap();
    let selected = ok(&router, &read("&q=cusTODian")).await;
    assert_eq!(selected["current"]["cid"], new);
    assert_eq!(selected["current"]["links"], json!([ROOT]));
    assert_eq!(selected["history"][0]["cid"], new);
    assert_eq!(selected["history"][1]["cid"], old);
    assert_eq!(selected["pages"][0]["stub"], true);
    assert_eq!(selected["pages"][0]["matches"], false);
    assert_eq!(selected["pages"][1]["matches"], true);
    let bookmark = read(&format!("&page={LEAF}&version={old}"));
    assert_eq!(ok(&router, &bookmark).await["current"]["body"], "The previous occupant");
    let wrong = read(&format!("&page={ROOT}&version={old}"));
    assert_eq!(query(&router, &wrong).await.0, StatusCode::NOT_FOUND);
    let prior = read(&format!("&page={LEAF}&version={new}"));
    let cached = router
        .clone()
        .oneshot(Request::get(&prior).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(cached.headers()[header::CACHE_CONTROL], "private, no-store");
    // Moving a page, then removing its former parent, must also clear that
    // parent's link from the history drawer and from a pinned version.
    indexer
        .ingest(&[page(LEAF, 5, content("Keep", "Moved")), delete(WORLD, PAGE, ROOT, 6)])
        .await
        .unwrap();
    let moved = ok(&router, &prior).await;
    for entry in [&moved["current"], &moved["history"][1]] {
        assert_eq!(entry["cid"], new);
        assert!(entry.get("parent").is_none());
        assert_eq!(entry["links"], json!([]));
    }
    indexer.ingest(&[delete(WORLD, PAGE, LEAF, 7)]).await.unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    for path in [
        bookmark,
        version(WORLD, PAGE, LEAF, &old),
        version(WORLD, PAGE, LEAF, &new),
    ] {
        assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(ok(&router, &format!("{SEARCH}&q=keep")).await["hits"], json!([]));

    // Another host can reuse a deleted page key. A late revision before
    // the deletion must not appear in the replacement's history either.
    let replacement = content("Harbor", "A bare quay");
    let late = content("Dungeon", "A hidden passage");
    let withdrawn = read(&format!("&page={LEAF}&version={}", cid(&late)));
    indexer
        .ingest(&[
            page(LEAF, 10, replacement),
            delete(WORLD, PAGE, LEAF, 9),
            page(LEAF, 8, late),
        ])
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let live = ok(&router, &read(&format!("&page={LEAF}"))).await;
    assert_eq!(live["current"]["title"], "Harbor");
    assert_eq!(live["history"].as_array().unwrap().len(), 1);
    for path in [prior, withdrawn] {
        assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    }
}

/// A standalone page or even a declaration is not a public profile. Omitting
/// this gate from search would leak titles that the page route refuses.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn directory_and_search_follow_the_same_public_audience() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    let mut child = content("Annex", ":::spoiler\nTreasure");
    child["content"]["parent"] = ROOT.into();
    let root = content("Library", "");
    indexer
        .ingest(&[world(WORLD), page(ROOT, 1, root.clone()), page(LEAF, 2, child)])
        .await
        .unwrap();
    let empty = json!({"hits":[]});
    let path = read(&format!("&page={LEAF}"));
    assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ok(&router, SEARCH).await, empty);
    indexer.ingest(&[profile(WORLD, 1, "name", "Haven")]).await.unwrap();
    let found = ok(&router, &format!("{SEARCH}&q=annex")).await;
    assert_eq!(found["hits"][0]["uri"], uri(WORLD, PAGE, LEAF));
    assert!(found["hits"][0].get("snippet").is_none());
    assert_eq!(ok(&router, &format!("{SEARCH}&q=treasure")).await, empty);
    let mut hidden = root.clone();
    hidden["labels"] = json!({"values":[{"val":"hide"}]});
    indexer.ingest(&[page(ROOT, 3, hidden)]).await.unwrap();
    assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ok(&router, SEARCH).await, empty);
    indexer.ingest(&[page(ROOT, 4, root)]).await.unwrap();
    assert_eq!(ok(&router, &path).await["current"]["title"], "Annex");
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ok(&router, SEARCH).await, empty);
    sqlx::query("DELETE FROM service.public_post_cutoff WHERE world = $1")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    indexer.ingest(&[inactive(WORLD)]).await.unwrap();
    assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ok(&router, SEARCH).await, empty);
}
