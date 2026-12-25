//! Discovery and player labels must reflect public, currently visible records.

use std::sync::Arc;

use atproto_dasl::compute_cid_from_json;
use axum::http::StatusCode;
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use motet_appview::projection;
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use serde_json::{Value, json};

use super::{
    AUTHOR, POST, SCENE, SCENES, TIME, WORLD, admission, delete, inactive, ok, post, post_edit, post_value, profile,
    query, record, router_as, scene, scene_path, scene_value, setup_with, space_record, uri, version, world,
};

const OTHER: &str = "did:plc:other";
const SEARCH: &str = "/xrpc/at.motet.pilot.searchWorlds";
const MINE: &str = "/xrpc/at.motet.pilot.listMyWorlds";
const FIND: &str = "/xrpc/at.motet.pilot.search";
const CONFIG: &str = "at.motet.pilot.worldConfig";
const PROFILE: &str = "at.motet.pilot.profile";
const CHARACTER: &str = "at.motet.pilot.character";
const SHEET: &str = "3jzfcijpj2z2a";

fn archive() -> Archive {
    Archive::new(Arc::new(InMemory::new()), "archive")
}

async fn restrict_world(pool: &sqlx::PgPool) {
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(pool)
        .await
        .expect("install public history cutoff");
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
    let last = json!({"did": WORLD, "displayName": "The 50%_Hall", "joinPolicy": "invite"});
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
    restrict_world(&pool).await;
    assert_eq!(ok(&author, MINE).await, json!({"worlds": []}));
    assert_eq!(ok(&router, SEARCH).await, json!({"worlds": [{"did": OTHER}]}));
}

/// Only the author's current public records may label a post. An inactive
/// account must not leave a link to a character sheet we no longer serve.
/// Joining old versions or accepting a post-supplied label would preserve a false name.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn author_labels_follow_the_author_but_the_admitted_did_never_changes() {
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
    for (changes, profile_cid, character, card_status) in [
        (
            &[identity(AUTHOR, "handle.invalid"), delete(AUTHOR, PROFILE, "self", 3)][..],
            "Player",
            Some("Nell"),
            StatusCode::OK,
        ),
        (
            &[
                identity(AUTHOR, "player.test"),
                profile(4, "Restored"),
                inactive(AUTHOR),
            ][..],
            "Restored",
            None,
            StatusCode::NOT_FOUND,
        ),
    ] {
        indexer.ingest(changes).await.unwrap();
        let page = read().await;
        let post = &page["posts"][0];
        assert_eq!(post["author"], AUTHOR);
        assert!(post.get("authorName").is_none());
        assert!(post.get("authorHandle").is_none());
        assert_eq!(post["characterName"].as_str(), character);
        let pin = version(AUTHOR, PROFILE, "self", profile_cid);
        assert_eq!(query(&router, &pin).await.0, StatusCode::NOT_FOUND);
        let card = version(AUTHOR, CHARACTER, SHEET, "sheet");
        assert_eq!(query(&router, &card).await.0, card_status);
    }
}

/// A hidden profile or card must not reappear via a byline or bookmark.
/// Checking only the requested CID would expose superseded and deleted names.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn public_names_and_pins_require_the_same_live_unlabeled_records() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    let path = format!("/xrpc/at.motet.pilot.getPublicProfile?author={AUTHOR}");
    let mut profile = json!({"$type": PROFILE, "createdAt": TIME, "displayName": "Keeper"});
    let mut card = json!({"$type": CHARACTER, "createdAt": TIME, "name": "Wren"});
    let cid = |value: &Value| compute_cid_from_json(value).unwrap().to_string();
    let mut events = public_cast();
    events.push(record(AUTHOR, PROFILE, "self", 4, &cid(&profile), profile.clone()));
    events.push(record(AUTHOR, CHARACTER, SHEET, 4, &cid(&card), card.clone()));
    let old_profile = version(AUTHOR, PROFILE, "self", &cid(&profile));
    let old_card = version(AUTHOR, CHARACTER, SHEET, &cid(&card));
    let labels = json!({"values": [{"val": "!hide"}]});
    card["labels"] = labels.clone();
    let hidden_card = cid(&card);
    // Hidden newer cards must not count toward the public page size.
    for suffix in 'a'..='t' {
        let key = format!("4jzfcijpj2z2{suffix}");
        events.push(record(AUTHOR, CHARACTER, &key, 5, &hidden_card, card.clone()));
    }
    indexer.ingest(&events).await.unwrap();
    let found = ok(&router, &path).await;
    assert_eq!(found["profile"]["displayName"], "Keeper");
    assert_eq!(found["characters"][0]["rkey"], SHEET);
    for pin in [&old_profile, &old_card] {
        assert_eq!(ok(&router, pin).await["current"], true);
    }
    profile["labels"] = labels;
    let hidden_profile = cid(&profile);
    indexer
        .ingest(&[
            record(AUTHOR, PROFILE, "self", 6, &hidden_profile, profile),
            record(AUTHOR, CHARACTER, SHEET, 6, &hidden_card, card),
        ])
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let page = ok(&router, &scene_path("")).await;
    assert!(page["posts"][0].get("authorName").is_none());
    assert!(page["posts"][0].get("characterName").is_none());
    for hidden in [
        path,
        old_profile,
        old_card,
        version(AUTHOR, PROFILE, "self", &hidden_profile),
        version(AUTHOR, CHARACTER, SHEET, &hidden_card),
    ] {
        assert_eq!(query(&router, &hidden).await.0, StatusCode::NOT_FOUND);
    }
}

fn config(did: &str, rev: u32, cid: &str, pin: &str, value: &Value) -> Event {
    record(
        did,
        CONFIG,
        "self",
        rev,
        cid,
        json!({"$type": CONFIG, "profileCid": pin, "config": value}),
    )
}

/// Home asks for live Worlds only. Dropping archived Worlds from search too
/// would leave their readers no way to find them.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn archived_worlds_leave_the_front_page_but_stay_searchable() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    indexer
        .ingest(&[
            world(WORLD),
            profile(WORLD, 1, "name", "Finished"),
            config(WORLD, 1, "archived", "name", &json!({"archived": true})),
            world(OTHER),
        ])
        .await
        .unwrap();
    assert_eq!(
        ok(&router, &format!("{SEARCH}?archived=false&limit=1")).await,
        json!({"worlds": [{"did": OTHER}]})
    );
    let found = ok(&router, &format!("{SEARCH}?q=finished")).await;
    assert_eq!(found["worlds"][0]["config"]["archived"], true);
    assert_eq!(
        query(&router, &format!("{SEARCH}?archived=no")).await.0,
        StatusCode::BAD_REQUEST
    );
}

/// The public listing must never join old or foreign settings to a new profile.
/// Reading the public repo alone would also leak restricted configuration after a cutoff.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn settings_require_the_current_public_world_and_exact_space_profile() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    let path = format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}");
    let search = format!("{SEARCH}?world={WORLD}&q=keepers&genre=COURT&language=fr,en");
    let settings = json!({
        "genre": "Court", "language": "en", "theme": {"preset": "vellum"},
        "recruiting": {"title": "Seeking keepers"}
    });
    indexer
        .ingest(&[
            world(WORLD),
            scene(SCENE),
            profile(WORLD, 1, "old", "Old"),
            config(OTHER, 1, "foreign", "old", &settings),
            config(WORLD, 2, "future", "new", &settings),
        ])
        .await
        .unwrap();
    assert!(ok(&router, &path).await.get("config").is_none());
    assert_eq!(ok(&router, &search).await, json!({"worlds": []}));
    let profile = "group.opensocial.profile";
    indexer
        .ingest(&[space_record(
            &super::meta(WORLD),
            WORLD,
            profile,
            "self",
            2,
            Some("new"),
            Some(json!({"$type": profile, "displayName": "Court", "description": "Letters", "joinPolicy": "open"})),
        )])
        .await
        .unwrap();
    let expected = json!({
        "did": WORLD, "displayName": "Court", "description": "Letters", "joinPolicy": "open", "config": settings
    });
    assert_eq!(ok(&router, &path).await, expected);
    assert_eq!(ok(&router, &search).await, json!({"worlds": [expected]}));
    assert_eq!(ok(&router, &scene_path("")).await["world"], expected);
    indexer
        .ingest(&[
            config(WORLD, 3, "bad", "new", &json!({"theme": {"preset": "url(external)"}})),
            config(WORLD, 2, "future", "new", &settings),
        ])
        .await
        .unwrap();
    let bad = ok(&router, &path).await;
    assert!(bad.get("config").is_none());
    assert!(bad.get("joinPolicy").is_none());
    assert_eq!(bad["displayName"], "Court");
    indexer
        .ingest(&[config(WORLD, 4, "latest", "new", &settings)])
        .await
        .unwrap();
    restrict_world(&pool).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(ok(&router, &path).await, json!({"did": WORLD}));
    assert_eq!(ok(&router, &search).await, json!({"worlds": []}));
    let pin = version(WORLD, CONFIG, "self", "latest");
    assert_eq!(query(&router, &pin).await.0, StatusCode::NOT_FOUND);
}

/// A delayed or malformed application form cannot erase the current name or
/// attach questions to another World, even if an account publishes a matching CID.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn approval_profile_stays_visible_until_a_valid_matching_form_arrives() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    let path = format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}");
    let mut group = profile(WORLD, 1, "profile", "Court");
    if let Event::SpaceRecord(record) = &mut group {
        record.record.as_mut().unwrap()["joinPolicy"] = json!("approval");
    }
    let fields = json!([
        {"id": "name", "kind": "short", "required": true, "label": "Name"},
        {"id": "pace", "kind": "short", "required": true, "label": "Posting pace"}
    ]);
    let form = json!({"recruiting": {"fields": fields}});
    indexer
        .ingest(&[group, config(OTHER, 1, "foreign", "profile", &form)])
        .await
        .unwrap();
    assert_eq!(ok(&router, SEARCH).await, json!({"worlds": []}));
    indexer.ingest(&[world(WORLD)]).await.unwrap();
    let profile = json!({"did": WORLD, "displayName": "Court"});
    assert_eq!(ok(&router, &path).await, profile);
    let incomplete = json!({"recruiting": {"fields": [fields[0]]}});
    indexer
        .ingest(&[config(WORLD, 2, "incomplete", "profile", &incomplete)])
        .await
        .unwrap();
    assert_eq!(ok(&router, &path).await, profile);
    indexer
        .ingest(&[config(WORLD, 3, "complete", "profile", &form)])
        .await
        .unwrap();
    let complete = ok(&router, &path).await;
    assert_eq!(complete["config"], form);
    assert_eq!(complete["joinPolicy"], "approval");
}

/// A World publishing both declarations must not inherit legacy settings, even if a
/// hostile public record supplies the exact beta CID. A missing beta about hides both.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn beta_public_metadata_does_not_inherit_the_legacy_join_policy_or_config() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    let path = format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}");
    let decl = "org.atgrp.declaration";
    let about = "org.atgrp.about";
    indexer
        .ingest(&[
            world(WORLD),
            profile(WORLD, 1, "legacy", "Old name"),
            record(WORLD, decl, "self", 2, "decl", json!({"$type": decl})),
            config(WORLD, 3, "reused", "beta", &json!({"genre": "Court"})),
        ])
        .await
        .unwrap();
    assert_eq!(ok(&router, &path).await, json!({"did": WORLD}));
    indexer
        .ingest(&[space_record(
            &format!("at:space/{WORLD}/org.atgrp.meta/self"),
            WORLD,
            about,
            "self",
            1,
            Some("beta"),
            Some(json!({"$type": about, "displayName": "Court", "description": "Letters", "joinPolicy": "open"})),
        )])
        .await
        .unwrap();
    assert_eq!(
        ok(&router, &path).await,
        json!({"did": WORLD, "displayName": "Court", "description": "Letters"})
    );
}

fn public_cast() -> Vec<Event> {
    let mut speak = post_value(WORLD, SCENE, "The 50%_Hall keeper");
    speak
        .as_object_mut()
        .expect("post")
        .insert("character".into(), json!(uri(AUTHOR, CHARACTER, SHEET)));
    vec![
        world(WORLD),
        scene(SCENE),
        profile(WORLD, 1, "name", "The Reach"),
        config(
            WORLD,
            2,
            "settings",
            "name",
            &json!({"genre": "Court", "language": "en"}),
        ),
        identity(WORLD, "reach.test"),
        identity(AUTHOR, "writer.test"),
        record(
            AUTHOR,
            PROFILE,
            "self",
            1,
            "player",
            json!({"$type": PROFILE, "createdAt": TIME, "displayName": "Keeper"}),
        ),
        record(
            AUTHOR,
            CHARACTER,
            SHEET,
            1,
            "sheet",
            json!({"$type": CHARACTER, "createdAt": TIME, "name": "Wren", "summary": "Keeper"}),
        ),
        post("p", 2, "original", speak),
        admission("a", "p", "original", AUTHOR, SCENE, 0, 1),
        post_edit("p", 3, "pending", post_value(WORLD, SCENE, "unadmitted")),
    ]
}

/// Results and World-scoped author matches must depend on a visible admission,
/// not a cast entry, hidden World, unadmitted edit, or old author version.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn search_checks_admitted_versions_author_links_and_world_cutoffs_together() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    indexer.ingest(&public_cast()).await.unwrap();
    let find = async |params: &str| ok(&router, &format!("{FIND}?{params}")).await;
    let visible = [
        "kind=posts&q=keeper%20%25_&by=%40Writer.Test&character=wren&lane=ic&from=2026-01-01&to=2026-01-01",
        "kind=scenes&q=room&genre=Court&language=fr,en",
        "kind=people&q=keeper&world=reach.test",
        "kind=characters&q=keeper&world=did:plc:world",
    ];
    let first = find(visible[0]).await;
    let hit = &first["hits"][0];
    assert_eq!(hit["snippet"], "The 50%_Hall keeper");
    assert_eq!(hit["author"], AUTHOR);
    assert_eq!(hit["place"], json!({"epoch": 0, "seq": 1}));
    assert_eq!(hit["authorHandle"], "writer.test");
    assert_eq!(hit["characterName"], "Wren");
    assert_eq!(hit["worldName"], "The Reach");
    for params in visible {
        assert_eq!(find(params).await["hits"].as_array().unwrap().len(), 1, "{params}");
    }
    let empty = json!({"hits": []});
    for filter in [
        "q=unadmitted",
        "q=keeper%20%25_&exact=true",
        "lane=ooc",
        "by=other.test",
        "from=2026-01-02",
    ] {
        assert_eq!(find(&format!("kind=posts&{filter}")).await, empty, "{filter}");
    }
    restrict_world(&pool).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    for params in visible {
        assert_eq!(find(params).await, empty, "{params}");
    }
    // The card itself remains public, but must carry no association with this World.
    let cards = find("kind=characters&q=keeper").await;
    assert_eq!(cards["hits"][0]["title"], "Wren");
    assert!(cards["hits"][0].get("world").is_none());
    indexer.ingest(&[inactive(AUTHOR)]).await.unwrap();
    assert_eq!(find("kind=characters&q=keeper").await, empty);
    assert_eq!(find("kind=people&q=keeper").await, empty);
}

/// Scenes store a location ID, which means nothing to a reader. Returning it
/// when the name is missing, or using settings for an old profile, mislabels the scene.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn scene_search_names_only_locations_in_the_current_public_settings() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    let id = "3jzfcijpj2z2b";
    let gate = json!({"id": id, "name": "The Gate"});
    let settings = |rev, pin, value: &Value| config(WORLD, rev, &format!("settings-{rev}"), pin, value);
    let mut located = scene_value(SCENE);
    located["location"] = json!(id);
    let mut events = public_cast();
    events.extend([
        record(WORLD, SCENES, SCENE, 3, "located", located.clone()),
        settings(3, "name", &json!({"genre": "Court", "locations": [gate]})),
    ]);
    indexer.ingest(&events).await.unwrap();
    let find = async |params: &str| ok(&router, &format!("{FIND}?kind=scenes&{params}")).await;
    let empty = json!({"hits": []});
    assert_eq!(find("q=gate&genre=court").await["hits"][0]["snippet"], "The Gate");
    for params in ["q=gate&genre=space".to_owned(), format!("q={id}")] {
        assert_eq!(find(&params).await, empty, "{params}");
    }

    let unnamed = [
        ("name", json!({})),
        ("name", json!({"arcs": [gate]})),
        ("name", json!({"locations": gate})),
        ("name", json!({"locations": [gate, gate]})),
        ("name", json!({"locations": [null, id, {"id": id}]})),
        ("name", json!({"locations": [{"id": id, "name": 7}]})),
        ("name", json!({"locations": [{"id": id, "name": "The Gate\n"}]})),
        ("name", json!({"locations": [{"id": id, "name": "Gate".repeat(41)}]})),
        (
            "name",
            json!({"locations": [{"id": id, "name": "The Gate", "labels": {"values": [{"val": "!hide"}]}}]}),
        ),
        ("old", json!({"locations": [gate]})),
    ];
    for (rev, (pin, value)) in (4_u32..).zip(unnamed) {
        indexer.ingest(&[settings(rev, pin, &value)]).await.unwrap();
        let hits = find("q=room").await;
        assert_eq!(hits["hits"][0]["scene"], SCENE, "{value}");
        assert!(hits["hits"][0].get("snippet").is_none(), "{value}");
        for term in ["gate", id] {
            assert_eq!(find(&format!("q={term}")).await, empty, "{value}");
        }
    }

    let renamed = json!({"locations": [{"id": id, "name": "Old wharf", "archived": true}]});
    indexer.ingest(&[settings(20, "name", &renamed)]).await.unwrap();
    assert_eq!(find("q=wharf").await["hits"][0]["snippet"], "Old wharf");
    assert_eq!(find("q=gate").await, empty);
    let mut hidden = located.clone();
    hidden["labels"] = json!({"values": [{"val": "!hide"}]});
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 21, "hidden", hidden)])
        .await
        .unwrap();
    assert_eq!(find("q=wharf&spoilers=true").await, empty);
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 22, "restored", located)])
        .await
        .unwrap();
    assert_eq!(find("q=wharf").await["hits"][0]["scene"], SCENE);
    restrict_world(&pool).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(find("q=wharf").await, empty);
}

/// A hidden replacement admission must withdraw its whole placement, not
/// resurrect a previous visible admission or credit its author in searches.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn hidden_admissions_cannot_establish_public_participation() {
    let (pool, _, mut indexer, router) = setup_with(archive()).await;
    indexer.ingest(&public_cast()).await.unwrap();
    let author = router_as(
        &pool,
        Caller::AppviewSession {
            did: AUTHOR.into(),
            handle: "writer.test".into(),
        },
    );
    assert_eq!(ok(&author, MINE).await["worlds"][0]["did"], WORLD);
    let page = scene_path("&limit=1");
    assert_eq!(ok(&router, &page).await["posts"][0]["cid"], "original");
    let mut hidden = admission("b", "p", "original", AUTHOR, SCENE, 0, 1);
    if let Event::Record(r) = &mut hidden {
        r.rev = "3l00000000005".into();
        r.record.as_mut().unwrap()["labels"] = json!({"values":[{"val":"!hide"}]});
    }
    indexer.ingest(&[hidden]).await.unwrap();
    assert_eq!(ok(&router, &page).await["posts"], json!([]));
    assert_eq!(ok(&author, MINE).await, json!({"worlds": []}));
    for kind in ["posts", "people", "characters"] {
        let search = format!("{FIND}?kind={kind}&world={WORLD}&spoilers=true");
        assert_eq!(ok(&router, &search).await, json!({"hits": []}));
    }
}

/// A scene warning belongs to the whole thread. Filtering it after paging
/// could reveal a title or leave a blank first page with no way to continue.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn a_labeled_scene_is_absent_from_lists_and_direct_reads_after_rebuild() {
    let (pool, archive, mut indexer, router) = setup_with(archive()).await;
    indexer.ingest(&public_cast()).await.unwrap();
    let old = version(WORLD, SCENES, SCENE, &format!("scene-{SCENE}"));
    assert_eq!(query(&router, &old).await.0, StatusCode::OK);
    let mut value = scene_value(SCENE);
    value["labels"] = json!({"values":[{"val":"!hide"}]});
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 6, "hidden", value), scene("tower")])
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let list = format!("/xrpc/at.motet.pilot.listScenes?actor={WORLD}&limit=1");
    let page = ok(&router, &list).await;
    assert_eq!(page["scenes"][0]["value"]["title"], "tower");
    assert!(page.get("cursor").is_none());
    for path in [scene_path(""), old, version(WORLD, SCENES, SCENE, "hidden")] {
        assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    }
}

/// A spoiler opt-in is not consent to every warning. Looking for a matching
/// label anywhere, or ignoring unrecognized labels, exposes hidden text.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn spoiler_search_excludes_hidden_mixed_and_malformed_labels() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    let mut events = vec![world(WORLD), scene(SCENE)];
    let labels = [
        json!({"values": [{"val": "!hide"}]}),
        json!({"values": [{"val": "hidden"}]}),
        json!({"values": [{"val": "!no-unauthenticated"}]}),
        json!({"values": [{"val": "!hide"}, {"val": "spoiler"}]}),
        json!({"values": [{"val": "unknown"}]}),
        json!({"values": "spoiler"}),
        json!(null),
        json!({"$type": "other", "values": [{"val": "spoiler"}]}),
        json!({"$type": "com.atproto.label.defs#selfLabels", "values": [{"val": "spoiler"}]}),
    ];
    for (seq, label) in (1_u32..).zip(labels) {
        let key = format!("p{seq}");
        let mut value = post_value(WORLD, SCENE, "Lantern");
        value["labels"] = label;
        events.extend([
            post(&key, seq, &key, value),
            admission(&key, &key, &key, AUTHOR, SCENE, 0, seq),
        ]);
    }
    indexer.ingest(&events).await.unwrap();
    let path = format!("{FIND}?kind=posts&q=Lantern");
    assert_eq!(ok(&router, &path).await, json!({"hits": []}));
    let page = ok(&router, &format!("{path}&spoilers=true")).await;
    let hits = page["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["uri"], uri(AUTHOR, POST, "p9"));
    assert_eq!(hits[0]["labeled"], true);
}

/// Filter before sorting and paging: a labelled post must not show up as a
/// continuation, and deleting the only matching author pin must withdraw the hit.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn search_pages_visible_places_and_bounds_untrusted_filter_input() {
    let (_, _, mut indexer, router) = setup_with(archive()).await;
    let mut spoiler = post_value(WORLD, SCENE, "Last page");
    spoiler["createdAt"] = json!("2026-01-02T00:00:00Z");
    spoiler["labels"] = json!({"values": [{"val": "spoiler"}]});
    let mut events = public_cast();
    events.extend([
        post("q", 4, "last", spoiler),
        admission("b", "q", "last", AUTHOR, SCENE, 0, 2),
    ]);
    indexer.ingest(&events).await.unwrap();
    let find = async |params: &str| ok(&router, &format!("{FIND}?kind=posts&limit=1&{params}")).await;
    let first = find("sort=newest").await;
    assert!(first.get("cursor").is_none());
    let newest = find("sort=newest&spoilers=true").await;
    assert_eq!(newest["hits"][0]["snippet"], "Last page");
    assert_eq!(newest["hits"][0]["labeled"], true);
    let cursor = newest["cursor"].as_str().unwrap();
    assert_eq!(find(&format!("sort=newest&spoilers=true&cursor={cursor}")).await, first);
    indexer.ingest(&[delete(AUTHOR, POST, "p", 5)]).await.unwrap();
    assert_eq!(find("sort=oldest").await, json!({"hits": []}));
    let mut closed = scene_value(SCENE);
    closed["state"] = json!("closed");
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 7, "closed", closed)])
        .await
        .unwrap();
    assert_eq!(find("spoilers=true&archived=false").await, json!({"hits": []}));
    for filter in [
        "cursor=1000",
        "limit=51",
        "exact=yes",
        "q=%00",
        "q=a&q=b",
        "from=2026-02-29",
        "sort=bad",
    ] {
        let path = format!("{FIND}?kind=posts&{filter}");
        assert_eq!(query(&router, &path).await.0, StatusCode::BAD_REQUEST, "{filter}");
    }
}
