//! Private, actor-bound decisions over a changing public projection.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use motet_appview::projection;
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt as _;

use super::{
    ADMISSION, AUTHOR, POST, SCENE, SCENES, TIME, WORLD, admission, delete, inactive, post, post_edit, post_value,
    record, router_as, scene, scene_value, setup_with, uri,
};

const READER: &str = "did:plc:reader";
const OTHER: &str = "did:plc:other";

struct Browser {
    router: Router,
    actor: &'static str,
    cookie: String,
}

impl Browser {
    async fn new(pool: &PgPool, actor: &'static str) -> Self {
        let session = Caller::AppviewSession {
            did: actor.into(),
            handle: "player.test".into(),
        };
        Self {
            router: router_as(pool, session),
            actor,
            cookie: super::browser_cookie(pool, actor).await,
        }
    }

    async fn call(&self, path: &str, header: &str, body: Option<Value>, status: StatusCode) -> Value {
        let request = Request::builder()
            .uri(format!("/xrpc/at.motet.pilot.inbox{path}"))
            .header(header::COOKIE, &self.cookie)
            .header("x-motet-account", header);
        let request = match body {
            None => request.body(Body::empty()),
            Some(value) => request
                .method("POST")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(value.to_string())),
        };
        let response = self
            .router
            .clone()
            .oneshot(request.expect("valid Inbox request"))
            .await
            .expect("Inbox handler");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        let actual = response.status();
        let bytes = to_bytes(response.into_body(), 100_000)
            .await
            .expect("bounded Inbox response");
        let data: Value = serde_json::from_slice(&bytes).expect("Inbox JSON");
        assert_eq!(actual, status, "{path}: {data}");
        if actual.is_success() {
            assert_eq!(data.get("actor").and_then(Value::as_str), Some(self.actor));
        }
        data
    }

    async fn get(&self, path: &str) -> Value {
        self.call(path, self.actor, None, StatusCode::OK).await
    }

    async fn save(&self, path: &str, mut data: Value) {
        data.as_object_mut()
            .expect("Inbox request")
            .insert("actor".into(), json!(self.actor));
        self.call(path, self.actor, Some(data), StatusCode::OK).await;
    }
}

fn history() -> Vec<Event> {
    let mut spoiler = post_value(WORLD, SCENE, "spoiler");
    spoiler
        .as_object_mut()
        .expect("post")
        .insert("labels".into(), json!({"values": [{"val":"spoiler"}]}));
    vec![
        scene(SCENE),
        scene("other"),
        post("p", 1, "first", post_value(WORLD, SCENE, "first")),
        admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
        post_edit("p", 2, "pending", post_value(WORLD, SCENE, "pending edit")),
        post("q", 3, "second", post_value(WORLD, SCENE, "second")),
        admission("b", "q", "second", AUTHOR, SCENE, 0, 2),
        post("r", 4, "third", post_value(WORLD, "other", "another scene")),
        admission("c", "r", "third", AUTHOR, "other", 0, 1),
        post("s", 5, "spoiler", spoiler),
        admission("d", "s", "spoiler", AUTHOR, SCENE, 0, 3),
    ]
}

/// A stale tab must not follow or mark items for the new account. Keeping
/// read state by position or in projection tables would lose it on replay.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn read_marks_follow_the_reader_and_placement_across_rebuilds() {
    let (pool, archive, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer.ingest(&history()).await.unwrap();
    let reader = Browser::new(&pool, READER).await;
    let other = Browser::new(&pool, OTHER).await;
    reader.call("", OTHER, None, StatusCode::UNAUTHORIZED).await;
    reader
        .call(
            "Update",
            READER,
            Some(json!({"actor":OTHER,"world":WORLD,"following":true})),
            StatusCode::UNAUTHORIZED,
        )
        .await;
    assert_eq!(other.get("").await["items"], json!([]));
    for browser in [&reader, &other] {
        browser
            .save("Update", json!({"world":WORLD,"scene":SCENE,"following":true}))
            .await;
    }
    let first = reader.get("?filter=unread&limit=1").await;
    assert_eq!(first["counts"]["watching"], 2);
    assert_eq!(first["items"][0]["postCid"], "second");
    let id = &first["items"][0]["id"];
    other
        .call(
            "Read",
            OTHER,
            Some(json!({"actor":OTHER,"id":id,"read":true})),
            StatusCode::NOT_FOUND,
        )
        .await;
    reader.save("Read", json!({"id":id,"read":true})).await;
    let next = reader
        .get(&format!("?filter=unread&cursor={}", first["cursor"].as_str().unwrap()))
        .await;
    assert_eq!(next["items"][0]["excerpt"], "first");
    assert_eq!(next["counts"]["unread"], 1);
    reader.save("Read", json!({"all":true,"read":true})).await;
    assert_eq!(reader.get("?filter=unread").await["items"], json!([]));
    reader.save("Read", json!({"id":id,"read":false})).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(reader.get("?filter=unread").await["items"], first["items"]);
    assert_eq!(other.get("").await["counts"]["unread"], 2);

    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let hidden = reader.get("?limit=1").await;
    assert_eq!(hidden["items"], json!([]));
    assert_eq!(hidden["counts"]["unread"], 0);
    assert!(hidden.get("cursor").is_none());
    assert_eq!(reader.get("Settings").await["subscriptions"], json!([]));
    reader
        .call(
            "Update",
            READER,
            Some(json!({"actor":READER,"world":WORLD,"following":true})),
            StatusCode::NOT_FOUND,
        )
        .await;
}

async fn seed_unavailable_watches(pool: &PgPool, count: i32) {
    sqlx::query(
        "INSERT INTO service.inbox_subscriptions(actor, world, scene, following) \
         SELECT $1, $2, 'old-' || i, true FROM generate_series(1, $3) i",
    )
    .bind(READER)
    .bind(WORLD)
    .bind(count)
    .execute(pool)
    .await
    .expect("seed watches for scenes no longer available");
}

/// The settings page cannot name vanished scenes. Reusing an old count or deleting
/// by World alone would discard another choice when one scene comes back.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn clearing_unavailable_watches_requires_the_current_count_and_preserves_live_choices() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer.ingest(&[scene(SCENE), scene("other")]).await.unwrap();
    let reader = Browser::new(&pool, READER).await;
    let other = Browser::new(&pool, OTHER).await;
    reader.save("Update", json!({"watching":"mute"})).await;
    seed_unavailable_watches(&pool, 100).await;
    let full = reader.get("Settings").await;
    assert_eq!(full["unavailable"], 100);
    assert_eq!(full["subscriptions"], json!([]));
    let response = full.to_string();
    assert!(!response.contains(WORLD));
    assert!(!response.contains("old-"));
    reader.save("Update", json!({"clearUnavailable":100})).await;
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    let live = reader.get("Settings").await;
    assert_eq!(live["watching"], "mute");
    assert!(live.get("unavailable").is_none());

    for browser in [&reader, &other] {
        browser
            .save("Update", json!({"world":WORLD,"scene":SCENE,"level":"mute"}))
            .await;
    }
    seed_unavailable_watches(&pool, 1).await;
    indexer.ingest(&[delete(WORLD, SCENES, SCENE, 3)]).await.unwrap();
    assert_eq!(reader.get("Settings").await["unavailable"], 2);
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 4, "restored", scene_value(SCENE))])
        .await
        .unwrap();
    for patch in [
        json!({"actor":READER,"clearUnavailable":2}),
        json!({"actor":READER,"clearUnavailable":1,"watching":"all"}),
        json!({"actor":READER,"clearUnavailable":1,"world":WORLD,"following":false}),
    ] {
        reader
            .call("Update", READER, Some(patch), StatusCode::BAD_REQUEST)
            .await;
    }
    assert_eq!(reader.get("Settings").await["unavailable"], 1);
    indexer.ingest(&[delete(WORLD, SCENES, SCENE, 5)]).await.unwrap();
    reader.save("Update", json!({"clearUnavailable":2})).await;
    assert_eq!(reader.get("Settings").await, live);
    assert_eq!(other.get("Settings").await["unavailable"], 1);
}

/// A vanished scene must not permanently consume a slot. Reclaiming it
/// automatically would also discard another reader's watch during a temporary outage.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_an_explicit_reset_releases_an_unavailable_subscription() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer.ingest(&[scene(SCENE), scene("other")]).await.unwrap();
    let reader = Browser::new(&pool, READER).await;
    let other = Browser::new(&pool, OTHER).await;
    for browser in [&reader, &other] {
        browser
            .save(
                "Update",
                json!({"world":WORLD,"scene":SCENE,"following":true,"level":"mute"}),
            )
            .await;
    }
    seed_unavailable_watches(&pool, 99).await;
    indexer.ingest(&[delete(WORLD, SCENES, SCENE, 3)]).await.unwrap();
    assert_eq!(reader.get("Settings").await["subscriptions"], json!([]));
    reader
        .call(
            "Update",
            READER,
            Some(json!({"actor":READER,"world":WORLD,"following":true})),
            StatusCode::BAD_REQUEST,
        )
        .await;
    for target in ["missing", SCENE, SCENE] {
        reader
            .save(
                "Update",
                json!({"world":WORLD,"scene":target,"following":false,"level":"inherit"}),
            )
            .await;
    }
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 4, "restored", scene_value(SCENE))])
        .await
        .unwrap();
    let subscriptions = reader.get("Settings").await;
    assert_eq!(subscriptions["subscriptions"].as_array().unwrap().len(), 1);
    assert!(subscriptions["subscriptions"][0].get("scene").is_none());
    let preserved = other.get("Settings").await;
    assert_eq!(preserved["subscriptions"][0]["scene"], SCENE);
    assert_eq!(preserved["subscriptions"][0]["level"], "mute");
}

/// Ranking a fixed prefix of World DIDs drops the newest reply. A World
/// reached through both play and a follow must still contribute only once.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn the_latest_reply_wins_across_all_played_worlds() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let mut events = Vec::with_capacity(201 * 5);
    for i in 0..=200 {
        let world = format!("did:plc:history{i:03}");
        let key = format!("entry-{i}");
        events.push(record(&world, SCENES, SCENE, 1, "room", scene_value(SCENE)));
        let mut reply = post_value(&world, SCENE, "Answer");
        reply["reply"] = json!({"uri":uri(AUTHOR,POST,&key),"cid":key});
        for (author, seq, value) in [(AUTHOR, 1, post_value(&world, SCENE, "Question")), (OTHER, 2, reply)] {
            let pin = format!("pin-{seq}");
            events.push(record(author, POST, &key, i + 1, &key, value));
            events.push(record(
                &world,
                ADMISSION,
                &pin,
                i + seq + 1,
                &pin,
                json!({
                    "$type":ADMISSION,"author":author,"scene":SCENE,"place":{"epoch":0,"seq":seq},
                    "post":{"uri":uri(author,POST,&key),"cid":key},"createdAt":TIME,"authorityRev":1
                }),
            ));
        }
    }
    indexer.ingest(&events).await.unwrap();
    let reader = Browser::new(&pool, AUTHOR).await;
    reader
        .save("Update", json!({"world":"did:plc:history000","following":true}))
        .await;
    let latest = reader.get("?filter=needs&limit=1").await;
    assert_eq!(latest["items"][0]["world"], "did:plc:history200");
    assert_eq!(latest["counts"]["needs"], 201);
    assert_eq!(latest["counts"]["player"], 201);
}

fn reply(key: &str, pin: &str, seq: u32) -> [Event; 2] {
    let mut reply = post_value(WORLD, SCENE, pin);
    let fields = reply.as_object_mut().expect("reply post");
    fields.insert("reply".into(), json!({"uri":uri(AUTHOR,POST,"p"),"cid":pin}));
    fields.insert("mentions".into(), json!([AUTHOR]));
    [
        record(READER, POST, key, seq, key, reply),
        record(
            WORLD,
            ADMISSION,
            key,
            3 + seq,
            key,
            json!({
                "$type":ADMISSION,"author":READER,"scene":SCENE,"place":{"epoch":0,"seq":seq},
                "post":{"uri":uri(READER,POST,key),"cid":key},"createdAt":TIME,"authorityRev":1
            }),
        ),
    ]
}

/// A reply to a pending edit must not trigger the direct-reply level. Neither
/// a cast list nor an old admission after deletion establishes participation.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn replies_and_participation_require_exact_live_admissions() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let reader = Browser::new(&pool, AUTHOR).await;
    let mut events = history();
    let mut cast = scene_value(SCENE);
    cast["cast"] = json!([AUTHOR, READER]);
    events.push(record(WORLD, SCENES, SCENE, 3, "cast", cast));
    events.extend(reply("m", "first", 4));
    events.extend(reply("n", "pending", 5));
    indexer.ingest(&events).await.unwrap();
    reader
        .save("Update", json!({"player":"replies", "mentions":true}))
        .await;
    let direct = reader.get("").await;
    assert_eq!(direct["counts"]["player"], 1);
    assert_eq!(direct["items"][0]["postCid"], "m");
    assert_eq!(direct["items"][0]["kind"], "reply");
    assert_eq!(direct["counts"]["needs"], 1);
    assert_eq!(direct["items"], reader.get("?filter=needs").await["items"]);
    indexer.ingest(&[delete(AUTHOR, POST, "p", 10)]).await.unwrap();
    assert_eq!(reader.get("").await["items"], json!([]));
    reader.save("Update", json!({"player":"all"})).await;
    assert_eq!(reader.get("").await["counts"]["player"], 2);
    indexer
        .ingest(&[
            delete(AUTHOR, POST, "q", 11),
            delete(AUTHOR, POST, "r", 12),
            delete(AUTHOR, POST, "s", 13),
        ])
        .await
        .unwrap();
    assert_eq!(reader.get("").await["items"], json!([]));
}

fn correction(key: &str, rev: u32, cid: &str, replaces: &str) -> Event {
    record(
        WORLD,
        ADMISSION,
        key,
        rev,
        &format!("admit-{key}"),
        json!({
            "$type":ADMISSION,"author":AUTHOR,"scene":SCENE,"place":{"epoch":0,"seq":1},
            "post":{"uri":uri(AUTHOR,POST,"p"),"cid":cid},"createdAt":TIME,"authorityRev":2,
            "replaces":replaces
        }),
    )
}

/// Ranking replies against today's CID would lose the real answer and count
/// the one pointing at an unadmitted draft when the World later accepts it.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn changing_the_answered_post_keeps_the_exact_reply_and_its_read_mark() {
    let (pool, archive, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let reader = Browser::new(&pool, AUTHOR).await;
    let mut events = history();
    events.extend(reply("m", "first", 4));
    events.extend(reply("n", "pending", 5));
    indexer.ingest(&events).await.unwrap();
    reader.save("Update", json!({"player":"replies"})).await;
    let first = reader.get("").await;
    let id = &first["items"][0]["id"];
    reader.save("Read", json!({"read":true,"id":id})).await;
    indexer
        .ingest(&[correction("change", 9, "pending", "first")])
        .await
        .unwrap();
    let edited = reader.get("?filter=needs").await;
    assert_eq!(edited["items"].as_array().unwrap().len(), 1);
    assert_eq!(&edited["items"][0]["id"], id);
    assert_eq!(edited["items"][0]["postCid"], "m");
    assert_eq!(edited["items"][0]["read"], true);
    assert_eq!(edited["counts"]["needs"], 0);
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(reader.get("").await, edited);

    // A later copy of the same admission cannot move that reply in time.
    let [_, mut republished] = reply("n", "pending", 5);
    if let Event::Record(r) = &mut republished {
        r.rev = "3l00000000010".into();
    }
    indexer.ingest(&[republished]).await.unwrap();
    assert_eq!(reader.get("").await, edited);
    // A -> B -> A leaves the reply attached just once.
    indexer
        .ingest(&[correction("back", 10, "first", "pending")])
        .await
        .unwrap();
    assert_eq!(reader.get("").await, edited);
    // Redirecting the other response by editing its reply field must not
    // produce a second alert for the first version.
    let mut redirect = post_value(WORLD, SCENE, "Changed my answer");
    redirect["reply"] = json!({"uri":uri(AUTHOR,POST,"p"),"cid":"first"});
    redirect["mentions"] = json!([AUTHOR]);
    indexer
        .ingest(&[
            record(READER, POST, "n", 6, "redirect", redirect),
            record(
                WORLD,
                ADMISSION,
                "redirect",
                11,
                "redirect",
                json!({
                    "$type":ADMISSION,"author":READER,"scene":SCENE,"place":{"epoch":0,"seq":5},
                    "post":{"uri":uri(READER,POST,"n"),"cid":"redirect"},"createdAt":TIME,"authorityRev":2,
                    "replaces":"n"
                }),
            ),
        ])
        .await
        .unwrap();
    assert_eq!(reader.get("").await, edited);
    // The muted intermediate version must stop the walk back to A, even
    // though exactly those bytes have returned to the screen.
    mute_words(&pool, AUTHOR, &["pending"]).await;
    assert_eq!(reader.get("").await["items"], json!([]));
}

/// A legacy correction drops a link to another World, but cannot make the
/// original mention or a reply to that version count after its target is hidden.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn alerts_cannot_depend_on_a_version_that_links_to_restricted_play() {
    const PAST: &str = "did:plc:past";
    let (pool, archive, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let mut original = mention("First");
    original["reply"] = json!({"uri":uri(OTHER,POST,"source"),"cid":"old"});
    let mut events = vec![
        mention_scene(),
        record(OTHER, POST, "source", 1, "old", post_value(PAST, SCENE, "Old")),
        post("p", 1, "first", original),
        admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
    ];
    events.extend(reply("answer", "first", 2));
    events.push(post_edit("p", 2, "second", mention("Second")));
    events.push(correction("change", 6, "second", "first"));
    indexer.ingest(&events).await.unwrap();
    let author = Browser::new(&pool, AUTHOR).await;
    let reader = Browser::new(&pool, READER).await;
    author
        .save(
            "Update",
            json!({"world":WORLD,"scene":SCENE,"following":true,"level":"replies"}),
        )
        .await;
    reader.save("Update", json!({"mentions":true})).await;
    assert_eq!(author.get("?filter=needs").await["items"][0]["kind"], "reply");
    assert_eq!(reader.get("?filter=needs").await["items"][0]["kind"], "mention");

    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)")
        .bind(PAST)
        .execute(&pool)
        .await
        .unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(author.get("").await["items"], json!([]));
    let page = reader.get("").await;
    assert_eq!(page["counts"]["needs"], 0);
    assert_eq!(page["items"][0]["kind"], "post");
    assert_eq!(page["items"][0]["excerpt"], "Second");

    indexer.ingest(&reply("new", "second", 4)).await.unwrap();
    let current = author.get("").await;
    assert_eq!(current["counts"]["needs"], 1);
    assert_eq!(current["items"][0]["postCid"], "new");
}

/// An old post URI is not enough. Missing versions and hidden duplicate
/// places must not allow marking an ambiguous or broken reply read.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_a_unique_unbroken_history_counts_as_a_reply() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let reader = Browser::new(&pool, AUTHOR).await;
    let mut events = history();
    events.extend(reply("m", "first", 4));
    events.push(correction("change", 8, "middle", "first"));
    events.push(correction("last", 9, "final", "middle"));
    events.push(post_edit("p", 4, "final", post_value(WORLD, SCENE, "Final")));
    indexer.ingest(&events).await.unwrap();
    reader.save("Update", json!({"player":"replies"})).await;
    assert_eq!(reader.get("").await["items"], json!([]));
    reader.save("Read", json!({"all":true,"read":true})).await;
    indexer
        .ingest(&[post_edit("p", 3, "middle", post_value(WORLD, SCENE, "Middle"))])
        .await
        .unwrap();
    let visible = reader.get("").await;
    assert_eq!(visible["counts"]["needs"], 1);
    let mut hidden = admission("duplicate", "p", "first", AUTHOR, SCENE, 0, 7);
    if let Event::Record(r) = &mut hidden {
        r.record.as_mut().unwrap()["labels"] = json!({"values":[{"val":"!hide"}]});
    }
    indexer.ingest(&[hidden]).await.unwrap();
    assert_eq!(reader.get("").await["items"], json!([]));
    reader
        .call(
            "Read",
            AUTHOR,
            Some(json!({"actor":AUTHOR, "id":visible["items"][0]["id"], "read":true})),
            StatusCode::NOT_FOUND,
        )
        .await;
}

/// Counting before filtering labels would expose a hidden placement or
/// silently mute a watcher under the wrong participation default.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_visible_placements_affect_roles_and_reply_counts() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let player = Browser::new(&pool, AUTHOR).await;
    let watcher = Browser::new(&pool, READER).await;
    let mut reply = post_value(WORLD, SCENE, "Answer");
    reply["reply"] = json!({"uri":uri(AUTHOR,POST,"p"),"cid":"first"});
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 1, "first", post_value(WORLD, SCENE, "Question")),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
            record(OTHER, POST, "q", 2, "reply", reply),
            record(
                WORLD,
                ADMISSION,
                "b",
                5,
                "second",
                json!({
                    "$type":ADMISSION,"author":OTHER,"scene":SCENE,"place":{"epoch":0,"seq":2},
                    "post":{"uri":uri(OTHER,POST,"q"),"cid":"reply"},"createdAt":TIME,"authorityRev":1
                }),
            ),
        ])
        .await
        .unwrap();
    for reader in [&player, &watcher] {
        reader
            .save("Update", json!({"world":WORLD,"scene":SCENE,"following":true}))
            .await;
    }
    assert_eq!(watcher.get("").await["counts"]["unread"], 2);
    assert_eq!(player.get("").await["counts"]["needs"], 1);
    player.save("Update", json!({"player":"mute"})).await;
    assert_eq!(player.get("").await["counts"]["unread"], 0);

    let labels = json!({"values":[{"val":"!hide"}]});
    let mut hidden = admission("a", "p", "first", AUTHOR, SCENE, 0, 1);
    if let Event::Record(r) = &mut hidden {
        r.rev = "3l00000000006".into();
        r.cid = Some("hidden".into());
        r.record.as_mut().unwrap()["labels"] = labels.clone();
    }
    indexer.ingest(&[hidden]).await.unwrap();
    assert_eq!(watcher.get("").await["counts"]["unread"], 1);
    let page = player.get("").await;
    assert_eq!(page["counts"]["watching"], 1);
    assert_eq!(page["counts"]["needs"], 0);
    assert_eq!(page["items"][0]["kind"], "post");
    assert_eq!(player.get("Settings").await["subscriptions"][0]["role"], "watching");

    let mut room = scene_value(SCENE);
    room["labels"] = labels;
    indexer
        .ingest(&[record(WORLD, SCENES, SCENE, 7, "closed", room)])
        .await
        .unwrap();
    assert_eq!(player.get("").await["items"], json!([]));
    assert_eq!(player.get("Settings").await["subscriptions"], json!([]));
    player
        .call(
            "Update",
            AUTHOR,
            Some(json!({"actor":AUTHOR,"world":WORLD,"scene":SCENE,"following":true})),
            StatusCode::NOT_FOUND,
        )
        .await;

    indexer
        .ingest(&[
            record(WORLD, SCENES, SCENE, 8, "restored", scene_value(SCENE)),
            inactive(OTHER),
        ])
        .await
        .unwrap();
    assert_eq!(watcher.get("").await["counts"]["unread"], 0);
}

/// The generic session rule also admits service tokens. A matching account
/// header alone cannot give those callers the browser's unread counts.
#[tokio::test]
async fn inbox_counts_require_a_browser_session() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://127.0.0.1:1/unused")
        .unwrap();
    let service = Caller::Service {
        did: READER.into(),
        lxm: "at.motet.pilot.inbox".into(),
        audience: "did:web:motet.test".into(),
        jti: None,
        expires_at: u64::MAX,
    };
    for caller in [Caller::Anonymous, service] {
        Browser {
            router: router_as(&pool, caller),
            actor: READER,
            cookie: String::new(),
        }
        .call("?filter=needs&limit=1", READER, None, StatusCode::UNAUTHORIZED)
        .await;
    }
}

async fn mute_words(pool: &PgPool, actor: &str, words: &[&str]) {
    sqlx::query("INSERT INTO service.moderation_safety VALUES ($1, gen_random_uuid(), '{}', '{}', $2, 'warn', 'warn')")
        .bind(actor)
        .bind(words)
        .execute(pool)
        .await
        .expect("set the reader’s muted words");
}

/// Lowercasing alone misses equivalent accents. Matching only the excerpt would
/// count a muted post and let mark-all silently consume it.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn word_mutes_match_canonical_equivalents_in_titles_and_full_bodies_before_counting_or_marking() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let body = format!("{} CAFÉ", "a".repeat(250));
    indexer
        .ingest(&[
            scene(SCENE),
            record(WORLD, SCENES, "other", 2, "title", scene_value("E\u{301}CLAT")),
            post("p", 1, "first", post_value(WORLD, SCENE, &body)),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
            post("q", 2, "second", post_value(WORLD, "other", "Plain")),
            admission("b", "q", "second", AUTHOR, "other", 0, 1),
            post("r", 3, "third", post_value(WORLD, SCENE, "Cafe")),
            admission("c", "r", "third", AUTHOR, SCENE, 0, 2),
            post("s", 4, "fourth", post_value(WORLD, SCENE, "E\u{301}clat")),
            admission("d", "s", "fourth", AUTHOR, SCENE, 0, 3),
        ])
        .await
        .unwrap();
    let reader = Browser::new(&pool, READER).await;
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    mute_words(&pool, READER, &["éclat", "cafe\u{301}"]).await;
    let page = reader.get("").await;
    assert_eq!(page["counts"]["unread"], 1);
    assert_eq!(page["items"][0]["excerpt"], "Cafe");
    reader.save("Read", json!({"all":true,"read":true})).await;
    sqlx::query("DELETE FROM service.moderation_safety WHERE actor = $1")
        .bind(READER)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(reader.get("?filter=unread").await["counts"]["unread"], 3);
}

/// An override changes delivery, not who is followed. A bad quiet-hours
/// update cannot silently enable mail, and safety filters still win.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn explicit_follows_respect_scene_precedence_and_safety_filters() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer.ingest(&history()).await.unwrap();
    let reader = Browser::new(&pool, READER).await;
    reader
        .save(
            "Update",
            json!({"watching":"mute","quietStart":"22:00","quietEnd":"06:00","timeZone":"Europe/Warsaw"}),
        )
        .await;
    let settings = reader.get("Settings").await;
    assert_eq!(settings["quietStart"], "22:00");
    for patch in [
        json!({"actor":READER,"email":"daily","quietStart":"25:00","quietEnd":"08:00"}),
        json!({"actor":READER,"email":"now","timeZone":"Not/AZone"}),
    ] {
        reader
            .call("Update", READER, Some(patch), StatusCode::BAD_REQUEST)
            .await;
    }
    assert_eq!(reader.get("Settings").await, settings);
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    assert_eq!(reader.get("").await["items"], json!([]));
    reader.save("Update", json!({"world":WORLD,"level":"all"})).await;
    assert_eq!(reader.get("").await["counts"]["watching"], 3);
    reader
        .save("Update", json!({"world":WORLD,"scene":SCENE,"level":"mute"}))
        .await;
    assert_eq!(reader.get("").await["counts"]["watching"], 1);
    reader
        .save("Update", json!({"world":WORLD,"scene":SCENE,"level":"inherit"}))
        .await;
    mute_words(&pool, READER, &["SECOND"]).await;
    assert_eq!(reader.get("").await["counts"]["watching"], 2);
    sqlx::query("UPDATE service.moderation_safety SET muted = ARRAY[$1::text] WHERE actor = $2")
        .bind(AUTHOR)
        .bind(READER)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(reader.get("").await["items"], json!([]));
    reader
        .save("Update", json!({"world":WORLD,"following":false,"level":"inherit"}))
        .await;
    assert_eq!(reader.get("Settings").await["subscriptions"], json!([]));
}

fn mention_scene() -> Event {
    let mut room = scene_value(SCENE);
    *room.get_mut("cast").expect("scene has a cast") = json!([AUTHOR, READER]);
    record(WORLD, SCENES, SCENE, 1, "room", room)
}

fn mention(body: &str) -> Value {
    let mut value = post_value(WORLD, SCENE, body);
    value
        .as_object_mut()
        .expect("post")
        .insert("mentions".into(), json!([READER]));
    value
}

/// Opting in only highlights eligible posts. Parsing body links, accepting a
/// partial cast match or treating a mention as a reply would add extra items.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn only_explicit_mentions_on_already_eligible_posts_need_attention() {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let reader = Browser::new(&pool, READER).await;
    let mut duplicate = mention("Duplicate");
    duplicate["mentions"] = json!([READER, READER]);
    let mut outsider = mention("Outside cast");
    outsider["mentions"] = json!([READER, OTHER]);
    let mut hidden = mention("Hidden");
    hidden["images"] = json!([{"alt":"CAFÉ"}]);
    indexer
        .ingest(&[
            mention_scene(),
            post("p", 1, "explicit", mention("Invitation")),
            admission("a", "p", "explicit", AUTHOR, SCENE, 0, 1),
            post("q", 2, "link", post_value(WORLD, SCENE, "@reader at://did:plc:reader")),
            admission("b", "q", "link", AUTHOR, SCENE, 0, 2),
            post("r", 3, "duplicate", duplicate),
            admission("c", "r", "duplicate", AUTHOR, SCENE, 0, 3),
            post("s", 4, "outsider", outsider),
            admission("d", "s", "outsider", AUTHOR, SCENE, 0, 4),
            post("t", 5, "muted", hidden),
            admission("e", "t", "muted", AUTHOR, SCENE, 0, 5),
        ])
        .await
        .unwrap();
    mute_words(&pool, READER, &["cafe\u{301}"]).await;
    reader.save("Update", json!({"mentions":true})).await;
    assert_eq!(reader.get("").await["items"], json!([]));
    reader
        .save("Update", json!({"world":WORLD,"following":true,"level":"replies"}))
        .await;
    assert_eq!(reader.get("").await["items"], json!([]));
    reader.save("Update", json!({"world":WORLD,"level":"all"})).await;
    let page = reader.get("?filter=needsUnread").await;
    assert_eq!(page["counts"]["all"], 4);
    assert_eq!(page["counts"]["needs"], 1);
    assert_eq!(page["items"][0]["postCid"], "explicit");
    assert_eq!(page["items"][0]["kind"], "mention");
    assert!(!page.to_string().contains("Hidden"));
    reader.save("Update", json!({"mentions":false})).await;
    assert_eq!(reader.get("?filter=needs").await["items"], json!([]));
    assert_eq!(reader.get("").await["counts"]["all"], 4);
}

/// A new World admission for an edit must not revive the alert. Ranking by
/// the newest pin would also show the old excerpt while the edit is missing.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn an_edit_preserves_the_original_read_mark_even_when_the_new_body_is_late() {
    let (pool, archive, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let reader = Browser::new(&pool, READER).await;
    indexer
        .ingest(&[
            mention_scene(),
            post("p", 1, "first", mention("First")),
            admission("a", "p", "first", AUTHOR, SCENE, 0, 1),
        ])
        .await
        .unwrap();
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    let first = reader.get("").await;
    assert_eq!(first["items"][0]["kind"], "post");
    let id = &first["items"][0]["id"];
    reader.save("Update", json!({"mentions":true})).await;
    reader.save("Read", json!({"read":true,"id":id})).await;
    let previous = json!({"uri":uri(WORLD,ADMISSION,"a"), "cid":"admit-a"});
    let mut edit = mention("Second");
    edit["previousAdmission"] = previous.clone();
    indexer
        .ingest(&[record(
            WORLD,
            ADMISSION,
            "b",
            5,
            "admit-b",
            json!({
                "$type":ADMISSION,"author":AUTHOR,"scene":SCENE,"place":{"epoch":0,"seq":1},
                "post":{"uri":uri(AUTHOR,POST,"p"),"cid":"second"},"createdAt":TIME,"authorityRev":2,
                "previousAdmission":previous, "replaces":"first"
            }),
        )])
        .await
        .unwrap();
    assert_eq!(reader.get("").await["items"], json!([]));
    indexer.ingest(&[post_edit("p", 2, "second", edit)]).await.unwrap();
    projection::rebuild(&pool, &archive).await.unwrap();
    let page = reader.get("?filter=needs").await;
    assert_eq!(&page["items"][0]["id"], id);
    assert_eq!(page["items"][0]["excerpt"], "Second");
    assert_eq!(page["items"][0]["read"], true);
    assert_eq!(reader.get("?filter=needsUnread").await["items"], json!([]));
}

async fn watched_world() -> (PgPool, Browser) {
    let (pool, _, mut indexer, _) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    indexer
        .ingest(&history())
        .await
        .expect("index the watched World before changing subscriptions");
    let reader = Browser::new(&pool, READER).await;
    reader.save("Update", json!({"world":WORLD,"following":true})).await;
    (pool, reader)
}

async fn wait_for_reader(pool: &PgPool, pid: i32) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() \
                 AND $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(pid)
            .fetch_one(pool)
            .await
            .expect("observe requests blocked by the reader fixture");
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("reader waits behind the held lock");
}

async fn start_conversion(pool: &PgPool) -> (sqlx::Transaction<'static, sqlx::Postgres>, i32) {
    let mut tx = pool.begin().await.expect("start an independent conversion transaction");
    let pid = sqlx::query_scalar("UPDATE service.public_read_epoch SET epoch = epoch + 1 RETURNING pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .expect("hold the public read epoch for the conversion");
    (tx, pid)
}

/// Even an abandoned conversion can hold up the response. Locking the session
/// first would prevent sign-out until the stale request completed or timed out.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn sign_out_overtakes_inbox_reads_and_changes_even_when_conversion_rolls_back() {
    let (pool, mut reader) = watched_world().await;
    let settings = reader.get("Settings").await;
    let page = reader.get("").await;
    assert_eq!(page["counts"]["unread"], 3);
    for (path, body) in [
        ("", None),
        ("Settings", None),
        ("Read", Some(json!({"actor":READER,"all":true,"read":true}))),
        (
            "Update",
            Some(json!({"actor":READER,"world":WORLD,"scene":SCENE,"following":true})),
        ),
    ] {
        let (tx, pid) = start_conversion(&pool).await;
        let (response, ()) = tokio::join!(reader.call(path, READER, body, StatusCode::UNAUTHORIZED), async {
            wait_for_reader(&pool, pid).await;
            sqlx::query("UPDATE service.oauth_sessions SET revoked = true")
                .execute(&pool)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
        });
        assert!(!response.to_string().contains(WORLD));
        reader = Browser::new(&pool, READER).await;
        assert_eq!(reader.get("Settings").await, settings);
        assert_eq!(reader.get("").await, page);
    }
}

/// Switching accounts changes the cookie binding without revoking the old
/// grant. A check of the session ID alone would still allow the old tab.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn switching_accounts_during_ranking_discards_the_page_and_pending_marks() {
    let (pool, mut reader) = watched_world().await;
    for (path, body) in [
        ("", None),
        ("Read", Some(json!({"actor":READER,"all":true,"read":true}))),
    ] {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE service.inbox_reads IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .unwrap();
        let pid = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tokio::join!(reader.call(path, READER, body, StatusCode::UNAUTHORIZED), async {
            wait_for_reader(&pool, pid).await;
            sqlx::query("UPDATE service.oauth_sessions SET browser_binding = sha256('switched'::bytea)")
                .execute(&pool)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
        });
        reader = Browser::new(&pool, READER).await;
        assert_eq!(reader.get("").await["counts"]["unread"], 3);
    }
}

/// Checking visibility before the cutoff wait would save a now-hidden scene.
/// The existing World watch must stay removable without naming that scene.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn conversion_refuses_a_waiting_scene_follow_but_allows_removing_the_old_watch() {
    let (pool, reader) = watched_world().await;
    let (mut tx, pid) = start_conversion(&pool).await;
    let follow = json!({"actor":READER,"world":WORLD,"scene":SCENE,"following":true});
    tokio::join!(
        reader.call("Update", READER, Some(follow), StatusCode::NOT_FOUND),
        async {
            wait_for_reader(&pool, pid).await;
            sqlx::query(
                "INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)",
            )
            .bind(WORLD)
            .execute(&mut *tx)
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
    );
    let settings = reader.get("Settings").await;
    assert_eq!(settings["unavailable"], 1);
    assert!(!settings.to_string().contains(WORLD));
    reader
        .save("Update", json!({"world":WORLD,"following":false,"level":"inherit"}))
        .await;
    assert!(reader.get("Settings").await.get("unavailable").is_none());
}

/// A request may have passed authentication before a block or a sign-out.
/// Keep the session row busy until ranking has finished, then revoke access.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL"]
async fn changing_safety_or_ending_the_session_while_reading_withholds_the_page() {
    enum Change {
        Mute,
        WorldBlock,
        AuthorBlock,
        SignOut,
    }

    let (pool, reader) = watched_world().await;
    for action in [Change::Mute, Change::WorldBlock, Change::AuthorBlock, Change::SignOut] {
        let mut tx = pool.begin().await.unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid() FROM service.oauth_sessions FOR UPDATE")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let change = async {
            wait_for_reader(&pool, pid).await;
            match action {
                Change::SignOut => {
                    sqlx::query("UPDATE service.oauth_sessions SET revoked = true")
                        .execute(&mut *tx)
                        .await
                        .unwrap();
                }
                Change::WorldBlock | Change::AuthorBlock => {
                    sqlx::query(
                        "INSERT INTO service.moderation_safety \
                         VALUES ($1, gen_random_uuid(), '{}', ARRAY[$2], '{}', 'warn', 'warn')",
                    )
                    .bind(if matches!(action, Change::WorldBlock) {
                        WORLD
                    } else {
                        AUTHOR
                    })
                    .bind(READER)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                }
                Change::Mute => mute_words(&pool, READER, &["first"]).await,
            }
            tx.commit().await.unwrap();
        };
        let status = if matches!(action, Change::SignOut) {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::CONFLICT
        };
        let (response, ()) = tokio::join!(reader.call("", READER, None, status), change);
        assert!(!response.to_string().contains("first"));
        if matches!(action, Change::WorldBlock | Change::AuthorBlock) {
            assert_eq!(reader.get("").await["items"], json!([]));
        }
        if matches!(action, Change::WorldBlock) {
            assert_eq!(reader.get("Settings").await["subscriptions"], json!([]));
            sqlx::query("DELETE FROM service.moderation_safety WHERE actor = $1")
                .bind(WORLD)
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(reader.get("").await["counts"]["unread"], 2);
        }
    }
    reader
        .call(
            "Update",
            READER,
            Some(json!({"actor":READER, "mentions":true})),
            StatusCode::UNAUTHORIZED,
        )
        .await;
    let fresh = Browser::new(&pool, READER).await;
    assert_eq!(fresh.get("Settings").await["mentions"], false);
}
