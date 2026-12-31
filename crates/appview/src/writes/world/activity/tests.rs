use atproto_dasl::compute_cid_from_json;
use object_store::memory::InMemory;
use serde_json::json;

use sqlx::PgPool;

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use crate::indexer::Indexer;

const ACTOR: &str = "did:web:player.test";
const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const TIME: &str = "2026-12-24T11:00:00.000Z";
const NAME: &str = "Harbour";
const CURSOR: &str = "bmV4dA";

fn cid(value: &Value) -> String {
    compute_cid_from_json(value).unwrap().to_string()
}

fn scene() -> Value {
    json!({"$type":"at.motet.pilot.scene", "title":"Café terrace", "state":"open", "turnDays":7,
           "cast":[ACTOR], "openedBy":ACTOR, "createdAt":TIME})
}

fn turn(key: &str, record: &Value) -> Value {
    json!({"kind":"turn", "world":WORLD, "worldName":NAME, "scene":key, "sceneCid":cid(record),
           "title":record["title"], "dueAt":TIME})
}

fn application(kind: &str) -> Value {
    json!({"kind":kind, "world":WORLD, "worldName":NAME, "updatedAt":TIME})
}

fn page(items: &Value) -> Value {
    json!({"actor":ACTOR, "items":items, "cursor":CURSOR})
}

/// Misrouted replies and new fields must fail the whole page. A well-formed
/// turn must not make it safe to forward the applicant’s private answers.
#[test]
fn application_activity_never_includes_answers_or_other_accounts() {
    let reply = page(&json!([application("accepted"), turn("room", &scene())]));
    assert!(validated(reply.clone(), ACTOR, None).is_ok());
    assert!(validated(reply.clone(), "did:web:other.test", None).is_err());
    for (index, key, value) in [
        (0, "answers", json!(["private"])),
        (0, "title", json!("private")),
        (0, "updatedAt", Value::Null),
        (0, "kind", json!("review")),
        (1, "updatedAt", json!(TIME)),
        (1, "sceneCid", json!("missing")),
        (1, "title", json!("a\nlabel")),
        (1, "dueAt", json!("tomorrow")),
        (1, "worldName", json!("é".repeat(321))),
    ] {
        let mut bad = reply.clone();
        bad["items"][index][key] = value;
        assert_eq!(validated(bad, ACTOR, None).unwrap_err(), upstream(), "{key}");
    }
}

/// Decisions can change between requests but never conflict within one.
/// Accepting a repeated cursor or unsorted turns would strand the next page.
#[test]
fn continuation_allows_changed_status_but_not_conflicts_or_loops() {
    let first = page(&json!([application("pending")]));
    let mut changed = page(&json!([application("revise")]));
    changed["cursor"] = json!("YWdhaW4");
    assert!(validated(first.clone(), ACTOR, Some("cHJpb3I")).is_ok());
    assert!(validated(first, ACTOR, Some(CURSOR)).is_err());
    assert!(validated(changed, ACTOR, Some("cHJpb3I")).is_ok());
    assert!(validated(page(&json!([])), ACTOR, None).is_ok());
    let early = turn("a", &scene());
    let late = turn("b", &scene());
    let invite = json!({"world":WORLD, "worldName":NAME, "kind":"invited"});
    assert!(validated(page(&json!([application("declined"), invite])), ACTOR, None).is_ok());
    let later_world = json!({"kind":"invited", "world":"did:plc:zzzzzzzzzzzzzzzzzzzzzzzz"});
    let too_many: Vec<_> = (0..5).map(|key| turn(&key.to_string(), &scene())).collect();
    for items in [
        json!(too_many),
        json!([later_world, invite]),
        json!([application("declined"), application("pending")]),
        json!([invite, application("declined")]),
        json!([late, early]),
        json!([early, early]),
    ] {
        assert!(validated(page(&items), ACTOR, None).is_err());
    }
}

fn record(key: &str, body: Value) -> Event {
    Event::Record(RecordEvent {
        did: WORLD.into(),
        collection: body["$type"].as_str().unwrap().into(),
        rkey: key.into(),
        rev: "3l22222222222".into(),
        action: Action::Create,
        cid: Some(cid(&body)),
        record: Some(body),
    })
}

fn profile() -> Value {
    json!({"$type":"group.opensocial.profile", "displayName":NAME, "joinPolicy":"invite"})
}

async fn setup() -> (PgPool, Indexer) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let space = format!("at:space/{WORLD}/group.opensocial.meta/self");
    let profile = profile();
    indexer
        .ingest(&[
            record("self", json!({"$type":"group.opensocial.declaration", "meta":space})),
            Event::SpaceRecord(SpaceRecordEvent {
                space,
                did: WORLD.into(),
                collection: "group.opensocial.profile".into(),
                rkey: "self".into(),
                rev: "3l22222222222".into(),
                action: Action::Create,
                cid: Some(cid(&profile)),
                record: Some(profile),
            }),
        ])
        .await
        .unwrap();
    (pool, indexer)
}

async fn visible(pool: &PgPool, items: &Value) -> Value {
    let mut reply = validated(page(items), ACTOR, None).unwrap();
    filter(&mut pool.acquire().await.unwrap(), &mut reply).await.unwrap();
    assert_eq!(reply.cursor.as_deref(), Some(CURSOR));
    serde_json::to_value(reply.items).unwrap()
}

/// Checking only the scene key could reveal a title before publication,
/// after a cast change or under a label. A stale public name is unsafe too.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_current_unlabelled_public_scene_can_show_a_turn() {
    let (pool, mut indexer) = setup().await;
    let items = json!([turn("room", &scene())]);
    assert_eq!(visible(&pool, &items).await, json!([]));
    indexer.ingest(&[record("room", scene())]).await.unwrap();
    assert_eq!(visible(&pool, &items).await, items);
    for (field, value) in [
        ("sceneCid", json!(cid(&json!({"older":true})))),
        ("title", json!("Unpublished")),
        ("worldName", json!("Private")),
    ] {
        let mut stale = items.clone();
        stale[0][field] = value;
        assert_eq!(visible(&pool, &stale).await, json!([]));
    }
    for (key, value) in [
        ("labels", json!([])),
        ("cast", json!(["did:web:other.test"])),
        ("turnDays", json!(5)),
        ("state", json!("closed")),
    ] {
        let mut bad = scene();
        if key == "cast" {
            bad["openedBy"] = json!("did:web:other.test");
        }
        bad[key] = value;
        let reply = json!([turn(key, &bad)]);
        indexer.ingest(&[record(key, bad)]).await.unwrap();
        assert_eq!(visible(&pool, &reply).await, json!([]));
    }
    indexer
        .ingest(&[record("self", json!({"$type":"org.atgrp.declaration"}))])
        .await
        .unwrap();
    assert_eq!(visible(&pool, &items).await, json!([]));
}

/// A live invitation cannot outlast a World takedown or an archived
/// settings record just because neither change removed the public profile.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn inactive_and_archived_worlds_stop_invitation_activity() {
    let (pool, mut indexer) = setup().await;
    let items = json!([{"kind":"invited", "world":WORLD}]);
    let account = |active| Event::Account {
        did: WORLD.into(),
        active,
        status: None,
    };
    indexer.ingest(&[account(false)]).await.unwrap();
    assert_eq!(visible(&pool, &items).await, json!([]));
    indexer.ingest(&[account(true)]).await.unwrap();
    assert_eq!(visible(&pool, &items).await, items);
    let config =
        json!({"$type":"at.motet.pilot.worldConfig", "profileCid":cid(&profile()), "config":{"archived":true}});
    indexer.ingest(&[record("self", config)]).await.unwrap();
    assert_eq!(visible(&pool, &items).await, json!([]));
}

/// A delayed host reply cannot bypass a mute or a closing World. Filtering
/// must retain the cursor and unrelated decisions when only a title matches.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn current_safety_and_cutoff_override_a_live_host_reply() {
    let (pool, mut indexer) = setup().await;
    indexer.ingest(&[record("room", scene())]).await.unwrap();
    let items = json!([application("accepted"), turn("room", &scene())]);
    assert_eq!(visible(&pool, &items).await, items);
    for (muted, blocked, words, expected) in [
        (vec![WORLD], vec![], vec![], json!([])),
        (vec![], vec![WORLD], vec![], json!([])),
        (vec![], vec![], vec!["HARBOUR"], json!([])),
        (vec![], vec![], vec!["CAFE\u{301}"], json!([application("accepted")])),
        (vec![], vec![], vec![], items.clone()),
    ] {
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers) \
             VALUES ($1,gen_random_uuid(),$2,$3,$4,'show','warn') ON CONFLICT (actor) DO UPDATE \
             SET muted = excluded.muted, blocked = excluded.blocked, words = excluded.words",
        )
        .bind(ACTOR)
        .bind(muted)
        .bind(blocked)
        .bind(words)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(visible(&pool, &items).await, expected);
    }
    sqlx::query(
        "INSERT INTO service.moderation_safety VALUES ($1, gen_random_uuid(), '{}', ARRAY[$2], '{}', 'warn', 'warn')",
    )
    .bind(WORLD)
    .bind(ACTOR)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(visible(&pool, &items).await, json!([]));
    sqlx::query("DELETE FROM service.moderation_safety WHERE actor = $1")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(visible(&pool, &items).await, items);
    sqlx::query("INSERT INTO service.public_post_cutoff(world,started) VALUES ($1,'{}')")
        .bind(WORLD)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(visible(&pool, &items).await, json!([]));
}
