//! An appearance is an admitted use, not a claim about membership or a cast list.

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use axum::http::StatusCode;
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use object_store::memory::InMemory;
use serde_json::{Value, json};

use super::{
    AUTHOR, SCENE, TIME, WORLD, admission, inactive, ok, post, post_edit, post_value, query, record, scene, setup_with,
    uri,
};

const CHARACTER: &str = "at.motet.pilot.character";
const KEY: &str = "3jzfcijpj2z2a";
const LIST: &str = "/xrpc/at.motet.pilot.listWorldCharacters?world=did:plc:world";

fn card(author: &str, rev: u32, name: &str) -> Event {
    let value = json!({"$type": CHARACTER, "name": name, "createdAt": TIME, "sheet":{"epithet":"Wanderer"}});
    let cid = compute_cid_from_json(&value)
        .expect("valid character record")
        .to_string();
    record(author, CHARACTER, KEY, rev, &cid, value)
}

fn speaks_as(author: &str) -> Value {
    let mut value = post_value(WORLD, SCENE, "First line");
    value
        .as_object_mut()
        .expect("post")
        .insert("character".into(), json!(uri(author, CHARACTER, KEY)));
    value
}

/// Joining the latest post would lose an appearance on an unadmitted edit. Matching
/// only the character URI would let someone else credit a player who never wrote here.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_visible_author_owned_pins_count_and_a_cutoff_also_hides_the_sheet() {
    let (pool, _, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let other = "did:plc:other";
    let sheet = format!("{LIST}&author={AUTHOR}&rkey={KEY}");
    let mut labeled = speaks_as(AUTHOR);
    labeled["labels"] = json!({"values":[{"val":"unknown"}]});
    let mut ooc = speaks_as(AUTHOR);
    ooc["register"] = json!("out-of-character");
    indexer
        .ingest(&[
            scene(SCENE),
            card(AUTHOR, 1, "Tern"),
            card(other, 1, "Unrelated"),
            post("p", 2, "first", speaks_as(AUTHOR)),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
            post_edit("p", 3, "edit", post_value(WORLD, SCENE, "Unaccepted edit")),
            post("q", 4, "foreign", speaks_as(other)),
            admission("b", "q", "foreign", AUTHOR, SCENE, 0, 2),
            post("r", 5, "labeled", labeled),
            admission("c", "r", "labeled", AUTHOR, SCENE, 0, 3),
            post("s", 6, "ooc", ooc),
            admission("d", "s", "ooc", AUTHOR, SCENE, 0, 4),
            post("t", 7, "pending", speaks_as(AUTHOR)),
            card(AUTHOR, 8, "Sparrow"),
        ])
        .await
        .unwrap();
    let page = ok(&router, LIST).await;
    assert_eq!(page["characters"].as_array().unwrap().len(), 1);
    assert_eq!(page["characters"][0]["card"]["name"], "Sparrow");
    assert_eq!(page["characters"][0]["posts"], 1);
    assert_eq!(page, ok(&router, &format!("{LIST}&q=wander")).await);
    let detail = ok(&router, &sheet).await;
    assert_eq!(detail["characters"], page["characters"]);
    assert_eq!(detail["scenes"][0]["place"], json!({"epoch":0,"seq":1}));
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
    assert_eq!(query(&router, &sheet).await.0, StatusCode::NOT_FOUND);
}

/// Filtering only on post visibility would retain the identity of a deactivated author.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn inactive_accounts_leave_no_character_attribution() {
    let (_, _, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer
        .ingest(&[
            scene(SCENE),
            card(AUTHOR, 1, "Tern"),
            post("p", 2, "first", speaks_as(AUTHOR)),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
            inactive(AUTHOR),
        ])
        .await
        .unwrap();
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
}
