//! An appearance is an admitted use, not a claim about membership or a cast list.

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use axum::http::StatusCode;
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use object_store::memory::InMemory;
use serde_json::{Value, json};

use super::{
    ADMISSION, AUTHOR, SCENE, TIME, WORLD, admission, delete, inactive, ok, post, post_edit, post_value, query, record,
    rolled_admission, scene, scene_path, setup_with, uri,
};

const LISTING: &str = "at.motet.pilot.worldCharacter";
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

fn listing_value(author: &str) -> Value {
    json!({"$type": LISTING, "author": author, "rkey": KEY, "createdAt": TIME})
}

fn listing(author: &str, rev: u32) -> Event {
    let value = listing_value(author);
    let cid = compute_cid_from_json(&value)
        .expect("valid character listing")
        .to_string();
    record(WORLD, LISTING, &format!("{author}.{KEY}"), rev, &cid, value)
}

fn speaks_as(author: &str) -> Value {
    let mut value = post_value(WORLD, SCENE, "First line");
    value
        .as_object_mut()
        .expect("post")
        .insert("character".into(), json!(uri(author, CHARACTER, KEY)));
    value
}

/// An author can copy every field of a genuine grant. Only an exact World
/// admission can confirm it, including after an edit or projection rebuild.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn npc_and_requested_roll_follow_the_original_pair_but_not_a_replacement_card() {
    let (pool, archive, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let owner = "did:web:keeper.test";
    let current = card(owner, 1, "Keeper");
    let Event::Record(record) = &current else {
        unreachable!()
    };
    let grant = "3k5c5oqqa2224";
    let prompt = "3k5c5oqqa2225";
    let mut original = post_value(WORLD, SCENE, "The door opened.");
    original["npc"] = json!({
        "author":owner, "controller":AUTHOR, "name":"Keeper", "grant":grant, "card":KEY, "cid":record.cid
    });
    original["rollPrompt"] = json!(prompt);
    original["roll"] = json!({"count":1, "sides":6, "modifier":0});
    let result = json!({"count":1, "sides":6, "modifier":0, "faces":[2], "total":2});
    let mut first = rolled_admission("a", "p", "A", 1, Some(result.clone()));
    if let Event::Record(event) = &mut first {
        let fields = event.record.as_mut().unwrap();
        fields["npcGrant"] = json!(grant);
        fields["rollPrompt"] = json!(prompt);
    }
    let mut revised = original.clone();
    revised.as_object_mut().unwrap().remove("roll");
    revised["body"] = json!("The door opens.");
    revised["previousAdmission"] = json!({"uri":uri(WORLD, ADMISSION, "a"), "cid":"admit-a"});
    let mut edit = admission("b", "p", "B", AUTHOR, SCENE, 1, 1);
    if let Event::Record(event) = &mut edit {
        event.rev = "3l00000000006".into();
        let fields = event.record.as_mut().unwrap();
        fields["previousAdmission"] = revised["previousAdmission"].clone();
        fields["replaces"] = json!("A");
    }
    indexer
        .ingest(&[
            scene(SCENE),
            current,
            edit,
            post_edit("p", 2, "B", revised),
            first,
            post("p", 1, "A", original.clone()),
            post("q", 3, "Q", original),
            rolled_admission("c", "q", "Q", 2, Some(result.clone())),
        ])
        .await
        .unwrap();
    let page = ok(&router, &scene_path("")).await;
    let posts = &page["posts"];
    assert_eq!(posts[0]["cid"], "B");
    assert_eq!(posts[0]["author"], AUTHOR);
    assert_eq!(posts[0]["npcName"], "Keeper");
    assert_eq!(posts[0]["answeredRoll"], true);
    assert_eq!(posts[0]["roll"], result);
    assert_eq!(posts[1]["roll"], result);
    assert!(posts[1].get("answeredRoll").is_none());
    assert!(posts[1].get("npcName").is_none());
    motet_appview::projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(ok(&router, &scene_path("")).await, page);
    indexer.ingest(&[card(owner, 2, "Successor")]).await.unwrap();
    let page = ok(&router, &scene_path("")).await;
    assert!(page["posts"][0].get("npcName").is_none());
    assert_eq!(page["posts"][0]["answeredRoll"], true);
    indexer
        .ingest(&[admission("d", "p", "A", AUTHOR, SCENE, 1, 3)])
        .await
        .unwrap();
    let page = ok(&router, &scene_path("&limit=1")).await;
    assert!(page["posts"][0].get("answeredRoll").is_none());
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
    indexer.ingest(&[listing(other, 8)]).await.unwrap();
    let listed = format!("{LIST}&author={other}&rkey={KEY}");
    assert_eq!(ok(&router, &listed).await["characters"][0]["posts"], 0);
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
    assert_eq!(query(&router, &sheet).await.0, StatusCode::NOT_FOUND);
    assert_eq!(query(&router, &listed).await.0, StatusCode::NOT_FOUND);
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

/// Joining only to posts loses new characters. Counting listings as posts fabricates
/// a scene for an unused card and doubles its first appearance.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn listings_need_a_live_card_but_not_a_scene_and_never_inflate_play() {
    let (pool, archive, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let key = format!("{AUTHOR}.{KEY}");
    let cid = compute_cid_from_json(&listing_value(AUTHOR)).unwrap().to_string();
    let listing = listing(AUTHOR, 2);
    let detail = format!("{LIST}&author={AUTHOR}&rkey={KEY}");
    indexer.ingest(&[super::world(WORLD), listing.clone()]).await.unwrap();
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
    indexer.ingest(&[card(AUTHOR, 1, "Sparrow")]).await.unwrap();
    let page = ok(&router, &detail).await;
    let entry = &page["characters"][0];
    assert_eq!(entry["card"]["name"], "Sparrow");
    assert_eq!(entry["listingCid"], cid);
    assert_eq!(entry["posts"], 0);
    assert_eq!(entry["sceneCount"], 0);
    assert!(entry.get("lastAt").is_none());
    assert_eq!(
        ok(&router, &format!("{LIST}&q=SPAR")).await["characters"],
        page["characters"]
    );
    motet_appview::projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(ok(&router, &detail).await, page);
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 2, "first", speaks_as(AUTHOR)),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
        ])
        .await
        .unwrap();
    let page = ok(&router, LIST).await;
    assert_eq!(page["characters"].as_array().unwrap().len(), 1);
    assert_eq!(page["characters"][0]["posts"], 1);
    indexer
        .ingest(&[delete(WORLD, LISTING, &key, 3), listing])
        .await
        .unwrap();
    let played = ok(&router, LIST).await;
    assert!(played["characters"][0].get("listingCid").is_none());
    assert_eq!(played["characters"][0]["posts"], 1);
    let hidden = json!({"$type":CHARACTER, "name":"Sparrow", "createdAt":TIME, "labels":{"values":[{"val":"!hide"}]}});
    let cid = compute_cid_from_json(&hidden).unwrap().to_string();
    indexer
        .ingest(&[record(AUTHOR, CHARACTER, KEY, 3, &cid, hidden)])
        .await
        .unwrap();
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
    assert_eq!(query(&router, &detail).await.0, StatusCode::NOT_FOUND);
    indexer.ingest(&[card(AUTHOR, 4, "Sparrow")]).await.unwrap();
    assert_eq!(ok(&router, LIST).await, played);
    indexer.ingest(&[delete(AUTHOR, CHARACTER, KEY, 5)]).await.unwrap();
    assert_eq!(query(&router, &detail).await.0, StatusCode::NOT_FOUND);
}

/// A listing CID from a different payload must not offer a card or a removal target.
/// Counting placements doubles a repeated pin; counting CIDs merges identical posts at two URIs.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_matching_listing_and_post_pins_count() {
    let (_, _, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let other_cid = compute_cid_from_json(&listing_value("did:plc:other"))
        .unwrap()
        .to_string();
    let wrong_pin = record(
        WORLD,
        LISTING,
        &format!("{AUTHOR}.{KEY}"),
        2,
        &other_cid,
        listing_value(AUTHOR),
    );
    indexer
        .ingest(&[scene(SCENE), card(AUTHOR, 1, "Tern"), wrong_pin])
        .await
        .unwrap();
    let detail = format!("{LIST}&author={AUTHOR}&rkey={KEY}");
    assert_eq!(ok(&router, LIST).await, json!({"characters":[]}));
    assert_eq!(query(&router, &detail).await.0, StatusCode::NOT_FOUND);

    indexer
        .ingest(&[
            post("p", 2, "same", speaks_as(AUTHOR)),
            post("q", 3, "same", speaks_as(AUTHOR)),
            admission("a", "p", "same", AUTHOR, SCENE, 0, 1),
            admission("b", "q", "same", AUTHOR, SCENE, 0, 2),
            admission("c", "p", "same", AUTHOR, SCENE, 1, 1),
        ])
        .await
        .unwrap();
    let page = ok(&router, &detail).await;
    assert!(page["characters"][0].get("listingCid").is_none());
    assert_eq!(page["characters"][0]["posts"], 2);
    assert_eq!(page["scenes"][0]["posts"], 2);
    assert_eq!(page["scenes"][0]["place"], json!({"epoch":1,"seq":1}));
}

/// The same record key and a shared name do not identify a player. Filtering after
/// pagination would lose the final author or put an unrelated card in their results.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn pre_play_search_pages_distinct_authors_and_filters_before_paging() {
    let (_, _, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let mut events = vec![super::world(WORLD), card(AUTHOR, 1, "Tern"), listing(AUTHOR, 2)];
    for i in 1..=25 {
        let author = format!("did:plc:player{i:02}");
        events.extend([card(&author, 1, "Finch"), listing(&author, i + 2)]);
    }
    indexer.ingest(&events).await.unwrap();
    let search = format!("{LIST}&q=fiN");
    let first = ok(&router, &search).await;
    let cursor = first["cursor"].as_str().unwrap();
    let second = ok(&router, &format!("{search}&cursor={cursor}")).await;
    assert!(second.get("cursor").is_none());
    let authors: Vec<_> = [&first, &second]
        .into_iter()
        .flat_map(|page| page["characters"].as_array().unwrap())
        .map(|entry| entry["author"].as_str().unwrap())
        .collect();
    assert_eq!(
        authors,
        (1..=25).map(|i| format!("did:plc:player{i:02}")).collect::<Vec<_>>()
    );
    assert_eq!(ok(&router, &format!("{search}&author=did:plc:player25")).await, second);
    assert_eq!(
        ok(&router, &format!("{search}&author={AUTHOR}")).await,
        json!({"characters":[]})
    );
}
