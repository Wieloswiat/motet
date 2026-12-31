//! Public reads must reflect admitted archive records, independently of delivery order.

#[path = "public_reads/characters.rs"]
mod characters;
#[path = "public_reads/cutoff.rs"]
mod cutoff;
#[path = "public_reads/directory.rs"]
mod directory;
#[path = "public_reads/inbox.rs"]
mod inbox;
#[path = "public_reads/lore.rs"]
mod lore;
#[path = "public_reads/post_history.rs"]
mod post_history;
mod support;

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::{Duration, Utc};
use motet_appview::api::{self, State};
use motet_appview::archive::Archive;
use motet_appview::auth::{pds::Grant, store::SessionStore};
use motet_appview::event::{Action, Event, RecordEvent, SpaceRecordEvent};
use motet_appview::indexer::Indexer;
use motet_appview::{MIGRATOR, projection};
use motet_xrpc::Caller;
use motet_xrpc::server::Authenticate;
use object_store::memory::InMemory;
use proptest::prelude::*;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt as _;

const WORLD: &str = "did:plc:world";
const AUTHOR: &str = "did:plc:author";
const SCENE: &str = "room";
const POST: &str = "at.motet.pilot.post";
const ADMISSION: &str = "at.motet.pilot.admission";
const CLOSING: &str = "at.motet.pilot.closing";
const SCENES: &str = "at.motet.pilot.scene";
const TIME: &str = "2026-01-01T00:00:00Z";

fn uri(did: &str, collection: &str, key: &str) -> String {
    format!("at://{did}/{collection}/{key}")
}

fn record(did: &str, collection: &str, key: &str, rev: u32, cid: &str, value: Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: collection.into(),
        rkey: key.into(),
        action: Action::Create,
        cid: Some(cid.into()),
        record: Some(value),
    })
}

fn delete(did: &str, collection: &str, key: &str, rev: u32) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: collection.into(),
        rkey: key.into(),
        action: Action::Delete,
        cid: None,
        record: None,
    })
}

fn inactive(did: &str) -> Event {
    Event::Account {
        did: did.into(),
        active: false,
        status: Some("deactivated".into()),
    }
}

fn world(did: &str) -> Event {
    record(
        did,
        "group.opensocial.declaration",
        "self",
        1,
        "world-cid",
        json!({
            "$type": "group.opensocial.declaration",
            "meta": meta(did)
        }),
    )
}

fn meta(did: &str) -> String {
    format!("at:space/{did}/group.opensocial.meta/self")
}

fn space_record(
    space: &str,
    did: &str,
    collection: &str,
    key: &str,
    rev: u32,
    cid: Option<&str>,
    value: Option<Value>,
) -> Event {
    Event::SpaceRecord(SpaceRecordEvent {
        space: space.into(),
        did: did.into(),
        rev: format!("3l{rev:011}"),
        collection: collection.into(),
        rkey: key.into(),
        action: if cid.is_some() { Action::Update } else { Action::Delete },
        cid: cid.map(str::to_owned),
        record: value,
    })
}

fn profile(did: &str, rev: u32, cid: &str, name: &str) -> Event {
    space_record(
        &meta(did),
        did,
        "group.opensocial.profile",
        "self",
        rev,
        Some(cid),
        Some(json!({"$type": "group.opensocial.profile", "displayName": name, "joinPolicy": "invite"})),
    )
}

fn scene(key: &str) -> Event {
    record(WORLD, SCENES, key, 2, &format!("scene-{key}"), scene_value(key))
}

fn scene_value(key: &str) -> Value {
    json!({"$type": SCENES, "title": key, "state": "open", "cast": [AUTHOR], "openedBy": AUTHOR, "createdAt": TIME})
}

fn post_value(world: &str, scene: &str, body: &str) -> Value {
    json!({"$type": POST, "world": world, "scene": scene, "body": body,
        "register": "in-character", "createdAt": TIME})
}

fn post(key: &str, rev: u32, cid: &str, value: Value) -> Event {
    record(AUTHOR, POST, key, rev, cid, value)
}

fn post_edit(key: &str, rev: u32, cid: &str, value: Value) -> Event {
    let mut edit = post(key, rev, cid, value);
    if let Event::Record(r) = &mut edit {
        r.action = Action::Update;
    }
    edit
}

fn admission(key: &str, post_key: &str, cid: &str, author: &str, scene: &str, epoch: u32, seq: u32) -> Event {
    record(
        WORLD,
        ADMISSION,
        key,
        3 + seq,
        &format!("admit-{key}"),
        json!({
            "$type": ADMISSION, "post": {"uri": uri(AUTHOR, POST, post_key), "cid": cid},
            "author": author, "scene": scene, "place": {"epoch": epoch, "seq": seq},
            "authorityRev": 1, "createdAt": TIME
        }),
    )
}

fn expected_post(key: &str, post_key: &str, cid: &str, epoch: u32, seq: u32, value: &Value) -> Value {
    json!({"admission": {"uri": uri(WORLD, ADMISSION, key), "cid": format!("admit-{key}")},
        "uri": uri(AUTHOR, POST, post_key), "cid": cid, "author": AUTHOR,
        "place": {"epoch": epoch, "seq": seq}, "value": value})
}

fn expected_scene(key: &str) -> Value {
    json!({"uri": uri(WORLD, SCENES, key), "cid": format!("scene-{key}"), "value": scene_value(key)})
}

async fn browser_cookie(pool: &PgPool, actor: &str) -> String {
    let grant = Grant {
        did: actor.into(),
        handle: "player.test".into(),
        pds: "https://pds.example".into(),
        issuer: "https://pds.example".into(),
        token_endpoint: "https://pds.example/oauth/token".into(),
        revocation_endpoint: None,
        access_token: "fixture-access".into(),
        refresh_token: "fixture-refresh".into(),
        expires_at: Utc::now().timestamp() + 600,
        scope: "atproto".into(),
        dpop_private_key: vec![3; 32],
    };
    let cookie = SessionStore::new(pool.clone(), [2; 32])
        .create_session(&grant, Utc::now() + Duration::hours(1))
        .await
        .expect("signed-in test reader");
    format!("__Host-motet_session={cookie}")
}

async fn setup() -> (PgPool, Archive, Indexer, axum::Router) {
    setup_with(Archive::new(motet_testkit::services::bucket(), "archive")).await
}

async fn setup_with(archive: Archive) -> (PgPool, Archive, Indexer, axum::Router) {
    let pool = motet_testkit::services::database().await;
    MIGRATOR.run(&pool).await.expect("migrations");
    let indexer = Indexer::start(pool.clone(), &archive).await.expect("indexer");
    let router = router_as(&pool, Caller::Anonymous);
    (pool, archive, indexer, router)
}

fn router_as(pool: &PgPool, caller: Caller) -> axum::Router {
    let authenticate: Authenticate = Arc::new(move |_| Box::pin(std::future::ready(Ok(caller.clone()))));
    api::router(
        Arc::new(State {
            pool: pool.clone(),
            auth: support::oauth(pool.clone()),
            client: support::client(),
        }),
        authenticate,
    )
    .expect("router")
}

async fn query(router: &axum::Router, path: &str) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).expect("request"))
        .await
        .expect("router response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.expect("response body");
    (status, serde_json::from_slice(&bytes).expect("JSON response"))
}

async fn ok(router: &axum::Router, path: &str) -> Value {
    let (status, body) = query(router, path).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn scene_path(extra: &str) -> String {
    format!("/xrpc/at.motet.pilot.getScene?actor={WORLD}&scene={SCENE}{extra}")
}

fn version(did: &str, collection: &str, key: &str, cid: &str) -> String {
    let uri = uri(did, collection, key);
    format!("/xrpc/at.motet.pilot.getRecordVersion?uri={uri}&cid={cid}")
}

async fn domain_views(pool: &PgPool) -> Vec<Vec<Value>> {
    let mut snapshots = Vec::new();
    for view in [
        "public_world_meta",
        "space_records",
        "worlds",
        "scenes",
        "posts",
        "admissions",
        "closings",
        "admitted_posts",
    ] {
        // The identifiers are fixed above, not supplied by a caller.
        let sql = format!("SELECT to_jsonb(v) FROM projection.{view} v ORDER BY to_jsonb(v)::text");
        snapshots.push(
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_all(pool)
                .await
                .expect("domain view"),
        );
    }
    snapshots
}

fn replay_streams() -> Vec<Vec<Event>> {
    let mut edited_admission = admission("edit", "p", "new-cid", AUTHOR, SCENE, 1, 2);
    if let Event::Record(r) = &mut edited_admission {
        r.rev = "3l00000000009".into();
        r.record.as_mut().expect("admission value")["replaces"] = json!("post-cid");
    }
    let closing = record(
        WORLD,
        CLOSING,
        "close",
        10,
        "close-cid",
        json!({
            "$type": CLOSING, "admission": {"uri": uri(WORLD, ADMISSION, "a"), "cid": "admit-a"},
            "post": {"uri": uri(AUTHOR, POST, "p"), "cid": "post-cid"}, "scene": SCENE,
            "place": {"epoch": 1, "seq": 2}, "createdAt": TIME
        }),
    );
    let edit = post_edit("p", 2, "new-cid", post_value(WORLD, SCENE, "edited"));
    vec![
        vec![
            world(WORLD),
            scene(SCENE),
            admission("removed", "q", "removed-cid", AUTHOR, SCENE, 1, 1),
            admission("a", "p", "post-cid", AUTHOR, SCENE, 1, 2),
            edited_admission,
            closing,
        ],
        vec![
            post("p", 1, "post-cid", post_value(WORLD, SCENE, "original")),
            edit,
            post("q", 3, "removed-cid", post_value(WORLD, SCENE, "removed")),
            delete(AUTHOR, POST, "q", 4),
            post("q", 5, "other-cid", post_value(WORLD, SCENE, "unadmitted replacement")),
        ],
    ]
}

// Every legal cross-repository delivery and retry yields the same admitted scene.
// Joining only on arrival would lose early admissions. A live URI alone
// would resurrect the withdrawn version when a different post took its key.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]
    #[test]
    #[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
    fn interleaved_redeliveries_and_archive_rebuild_preserve_public_reads(
        delivery in motet_testkit::delivery::deliveries(replay_streams(), 4)
    ) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(async {
            let (pool, archive, mut indexer, router) = setup().await;
            for event in delivery {
                indexer.ingest(&[event]).await.expect("ingest");
            }
            let expected = json!({"world": {"did": WORLD}, "scene": expected_scene(SCENE),
                "posts": [expected_post("edit", "p", "new-cid", 1, 2, &post_value(WORLD, SCENE, "edited"))]});
            let before = ok(&router, &scene_path("")).await;
            prop_assert_eq!(&before, &expected);
            let views = domain_views(&pool).await;
            projection::rebuild(&pool, &archive).await.expect("archive rebuild");
            prop_assert_eq!(domain_views(&pool).await, views);
            prop_assert_eq!(ok(&router, &scene_path("")).await, expected);
            Ok(())
        })?;
    }
}

fn rolled_admission(key: &str, post_key: &str, cid: &str, seq: u32, result: Option<Value>) -> Event {
    let mut decision = admission(key, post_key, cid, AUTHOR, SCENE, 1, seq);
    if let (Event::Record(record), Some(result)) = (&mut decision, result) {
        record.record.as_mut().expect("World decision")["roll"] = result;
    }
    decision
}

/// A badge belongs to the exact admitted post, even when the author's current
/// request changed. Never display author-supplied faces or malformed World results.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn scene_rolls_follow_only_matching_world_and_post_pins() {
    let (pool, archive, mut indexer, router) = setup().await;
    let request = json!({"count":2,"sides":6,"modifier":-3});
    let result = json!({"count":2,"sides":6,"modifier":-3,"faces":[1,6],"total":4});
    let mut extended = result.clone();
    extended["note"] = json!("untrusted");
    let mut invalid = result.clone();
    invalid["total"] = json!(0);
    let mut events = vec![world(WORLD), scene(SCENE)];
    for (seq, input, outcome) in [
        (1, request.clone(), Some(result.clone())),
        (2, json!({"count":2,"sides":8,"modifier":-3}), Some(result.clone())),
        (3, request.clone(), Some(extended)),
        (4, request.clone(), Some(invalid)),
        (5, result.clone(), Some(result.clone())),
        (6, request.clone(), None),
        (7, request, Some(json!("bad"))),
    ] {
        let key = format!("p{seq}");
        let mut value = post_value(WORLD, SCENE, "A challenge");
        value["roll"] = input;
        let decision = rolled_admission(&key, &key, &key, seq, outcome);
        events.extend([decision, post(&key, seq, &key, value)]);
    }
    events.push(post_edit("p1", 8, "new", post_value(WORLD, SCENE, "No longer asking")));
    indexer.ingest(&events).await.expect("ingest rolls");
    let page = ok(&router, &scene_path("")).await;
    let posts = page["posts"].as_array().expect("admitted prose");
    assert_eq!(posts.len(), 7);
    assert_eq!(posts[0]["cid"], "p1");
    assert_eq!(posts[0]["roll"], result);
    let admission = version(WORLD, ADMISSION, "p1", "admit-p1");
    assert_eq!(ok(&router, &admission).await["value"]["roll"], result);
    assert!(posts[1..].iter().all(|post| post.get("roll").is_none()));
    projection::rebuild(&pool, &archive).await.expect("archive rebuild");
    assert_eq!(ok(&router, &scene_path("")).await, page);
    indexer
        .ingest(&[delete(AUTHOR, POST, "p1", 9)])
        .await
        .expect("delete rolled post");
    let deleted = ok(&router, &scene_path("")).await;
    assert_eq!(query(&router, &admission).await.0, StatusCode::NOT_FOUND);
    assert!(
        deleted["posts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|post| post.get("roll").is_none())
    );
}

/// Replacing only the prose must not detach the original World roll or let a
/// later decision supply a new one. Reissuing the first pin cannot undo the edit.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn an_edit_keeps_only_the_roll_from_the_first_admitted_pair() {
    let (pool, archive, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let mut original = post_value(WORLD, SCENE, "I look at the door.");
    original["roll"] = json!({"count":1,"sides":6,"modifier":0});
    let result = json!({"count":1,"sides":6,"modifier":0,"faces":[2],"total":2});
    let admission = rolled_admission("a", "p", "A", 1, Some(result.clone()));
    let pin = json!({"uri":uri(WORLD,ADMISSION,"a"),"cid":"admit-a"});
    let mut body = post_value(WORLD, SCENE, "I listen at the door.");
    body["previousAdmission"] = pin.clone();
    let mut correction = rolled_admission("b", "p", "B", 1, None);
    if let Event::Record(r) = &mut correction {
        r.rev = "3l00000000005".into();
        let fields = r.record.as_mut().expect("World decision");
        fields["replaces"] = json!("A");
        fields["previousAdmission"] = pin;
    }
    let mut repeat = admission.clone();
    if let Event::Record(r) = &mut repeat {
        r.rev = "3l00000000006".into();
    }
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 1, "A", original),
            correction,
            post_edit("p", 2, "B", body.clone()),
            repeat,
            admission,
        ])
        .await
        .unwrap();
    let exact = version(WORLD, ADMISSION, "a", "admit-a");
    let observed = async || {
        let page = ok(&router, &scene_path("")).await;
        let mut expected = expected_post("b", "p", "B", 1, 1, &body);
        expected["roll"] = result.clone();
        assert_eq!(page["posts"], json!([expected]));
        assert_eq!(ok(&router, &exact).await["value"]["roll"], result);
    };
    observed().await;
    projection::rebuild(&pool, &archive).await.unwrap();
    observed().await;

    indexer
        .ingest(&[rolled_admission("c", "p", "A", 2, Some(result))])
        .await
        .unwrap();
    let page = ok(&router, &scene_path("")).await;
    assert_eq!(page["posts"].as_array().unwrap().len(), 2);
    assert!(
        page["posts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p.get("roll").is_none())
    );
    assert_eq!(query(&router, &exact).await.0, StatusCode::NOT_FOUND);
}

/// The latest World decision is still a barrier after withdrawal. Deleting
/// an edit cannot make the previous text the newest visible text again.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn withdrawing_a_correction_does_not_restore_superseded_prose() {
    let (pool, archive, mut indexer, router) = setup_with(Archive::new(Arc::new(InMemory::new()), "archive")).await;
    let mut edit = admission("b", "p", "B", AUTHOR, SCENE, 0, 1);
    if let Event::Record(r) = &mut edit {
        r.rev = "3l00000000005".into();
        r.record.as_mut().unwrap()["replaces"] = json!("A");
    }
    indexer
        .ingest(&[
            scene(SCENE),
            admission("a", "p", "A", AUTHOR, SCENE, 0, 1),
            post("p", 1, "A", post_value(WORLD, SCENE, "Original")),
            edit,
            post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction")),
        ])
        .await
        .unwrap();
    assert_eq!(ok(&router, &scene_path("")).await["posts"][0]["cid"], "B");
    indexer.ingest(&[delete(WORLD, ADMISSION, "b", 6)]).await.unwrap();
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
}

/// A World cannot present two rolls for the same pin by placing it on different
/// pages. Exact reads must not reveal those results or a deactivated World's roll.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn public_rolls_require_one_visible_placement_even_across_pages() {
    let (_, _, mut indexer, router) = setup().await;
    let mut value = post_value(WORLD, SCENE, "Roll once");
    value["roll"] = json!({"count":1,"sides":6,"modifier":0});
    let outcome = |face: u8| json!({"count":1,"sides":6,"modifier":0,"faces":[face],"total":face});
    indexer
        .ingest(&[
            scene(SCENE),
            post("p", 1, "same", value.clone()),
            post("q", 2, "same", value),
            rolled_admission("a", "p", "same", 1, Some(outcome(2))),
            rolled_admission("b", "q", "same", 2, Some(outcome(3))),
            rolled_admission("c", "p", "same", 3, Some(outcome(6))),
        ])
        .await
        .expect("two placements of one pin and one unrelated roll");
    let first = ok(&router, &scene_path("&limit=1")).await;
    let cursor = first["cursor"].as_str().expect("next page");
    let next = ok(&router, &scene_path(&format!("&cursor={cursor}"))).await;
    for (post, seq, key) in [(&first["posts"][0], 1, "a"), (&next["posts"][1], 3, "c")] {
        assert_eq!(post["place"]["seq"], seq);
        assert_eq!(post["value"]["body"], "Roll once");
        assert!(post.get("roll").is_none());
        let path = version(WORLD, ADMISSION, key, &format!("admit-{key}"));
        assert_eq!(query(&router, &path).await.0, StatusCode::NOT_FOUND);
    }
    let unique = version(WORLD, ADMISSION, "b", "admit-b");
    assert_eq!(next["posts"][0]["roll"], outcome(3));
    assert_eq!(ok(&router, &unique).await["value"]["roll"], outcome(3));
    indexer.ingest(&[inactive(WORLD)]).await.expect("deactivate World");
    assert_eq!(query(&router, &unique).await.0, StatusCode::NOT_FOUND);
}

fn named_scene_streams() -> Vec<Vec<Event>> {
    let mut final_scene = scene_value(SCENE);
    *final_scene.get_mut("cast").expect("fixture scene has a cast") = json!([AUTHOR, "did:plc:player"]);
    let mut update = record(WORLD, SCENES, SCENE, 4, "scene-new", final_scene);
    if let Event::Record(scene) = &mut update {
        scene.action = Action::Update;
    }
    vec![
        vec![
            Event::Identity {
                did: WORLD.into(),
                handle: Some("world.test".into()),
            },
            world(WORLD),
            scene(SCENE),
            update,
        ],
        vec![
            profile(WORLD, 1, "profile-old", "Old Reach"),
            profile(WORLD, 2, "profile-new", "The Reach"),
        ],
    ]
}

// The current cast, opener and public Space name survive redelivery and an offline rebuild.
// Treating Space revisions as public-repo revisions, or restoring an old scene, loses current data.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]
    #[test]
    #[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
    fn public_profile_and_scene_cast_survive_interleaving_redelivery_and_rebuild(
        delivery in motet_testkit::delivery::deliveries(named_scene_streams(), 4)
    ) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(async {
            let (pool, archive, mut indexer, router) = setup().await;
            for event in delivery {
                indexer.ingest(&[event]).await.expect("ingest");
            }

            let expected_scene = json!({
                "uri": uri(WORLD, SCENES, SCENE),
                "cid": "scene-new",
                "value": {
                    "$type": SCENES, "title": SCENE, "state": "open",
                    "cast": [AUTHOR, "did:plc:player"], "openedBy": AUTHOR, "createdAt": TIME
                }
            });
            let expected = json!({
                "world": {"did": WORLD, "handle": "world.test", "displayName": "The Reach", "joinPolicy": "invite"},
                "scene": expected_scene, "posts": []
            });
            let before = ok(&router, &scene_path("")).await;
            prop_assert_eq!(&before, &expected);
            let listing = ok(&router, "/xrpc/at.motet.pilot.listScenes?actor=world.test").await;
            prop_assert_eq!(&listing["scenes"], &json!([expected["scene"]]));
            prop_assert_eq!(
                ok(&router, "/xrpc/at.motet.pilot.getWorld?actor=WORLD.TEST").await,
                json!({"did": WORLD, "handle": "world.test", "displayName": "The Reach", "joinPolicy": "invite"})
            );
            let projected: (Value, String) = sqlx::query_as(
                "SELECT cast_dids, opened_by FROM projection.scenes WHERE world_did = $1 AND rkey = $2"
            )
            .bind(WORLD)
            .bind(SCENE)
            .fetch_one(&pool)
            .await
            .expect("scene projection");
            prop_assert_eq!(projected, (json!([AUTHOR, "did:plc:player"]), AUTHOR.to_owned()));
            let views = domain_views(&pool).await;
            projection::rebuild(&pool, &archive).await.expect("archive rebuild");
            prop_assert_eq!(domain_views(&pool).await, views);
            prop_assert_eq!(ok(&router, &scene_path("")).await, expected);
            indexer
                .ingest(&[delete(WORLD, SCENES, SCENE, 5), scene(SCENE)])
                .await
                .expect("scene deletion and stale redelivery");
            let (status, _) = query(&router, &scene_path("")).await;
            prop_assert_eq!(status, StatusCode::NOT_FOUND);
            prop_assert_eq!(
                ok(&router, "/xrpc/at.motet.pilot.listScenes?actor=world.test").await,
                json!({"scenes": []})
            );
            let deleted_views = domain_views(&pool).await;
            projection::rebuild(&pool, &archive).await.expect("rebuild deleted scene");
            prop_assert_eq!(domain_views(&pool).await, deleted_views);
            prop_assert_eq!(query(&router, &scene_path("")).await.0, StatusCode::NOT_FOUND);
            Ok(())
        })?;
    }
}

/// A public World name belongs to its own declared meta Space, not its public repo or another Space.
/// An unscoped join or a stale declaration would expose the wrong or no longer public name.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
#[expect(
    clippy::too_many_lines,
    reason = "The ordered visibility and tombstone transitions share one World and archive"
)]
async fn public_name_requires_current_matching_meta_and_respects_profile_tombstones() {
    let (pool, archive, mut indexer, router) = setup().await;
    let profile_type = "group.opensocial.profile";
    let other = "did:plc:other";
    let value = |name: &str| json!({"$type": profile_type, "displayName": name, "joinPolicy": "invite"});
    let before_declaration = vec![
        scene(SCENE),
        record(
            WORLD,
            profile_type,
            "self",
            3,
            "repo-profile",
            value("Public repo impostor"),
        ),
        profile(other, 1, "other-profile", "Other World"),
        space_record(
            &meta(WORLD),
            other,
            profile_type,
            "self",
            1,
            Some("foreign-repo"),
            Some(value("Foreign repo")),
        ),
        space_record(
            &meta(WORLD),
            WORLD,
            profile_type,
            "other",
            1,
            Some("wrong-key"),
            Some(value("Wrong key")),
        ),
    ];
    indexer
        .ingest(&before_declaration)
        .await
        .expect("records without a declaration");
    let world_path = format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));

    indexer.ingest(&[world(WORLD)]).await.expect("public declaration");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));
    indexer
        .ingest(&[
            profile(WORLD, 1, "name-old", "Old Reach"),
            profile(WORLD, 2, "name-new", "The Reach"),
            profile(WORLD, 1, "name-old", "Old Reach"),
        ])
        .await
        .expect("current name and stale redelivery");
    assert_eq!(
        ok(&router, &world_path).await,
        json!({"did": WORLD, "displayName": "The Reach", "joinPolicy": "invite"})
    );
    assert_eq!(ok(&router, &scene_path("")).await["world"]["displayName"], "The Reach");

    let removed = space_record(&meta(WORLD), WORLD, profile_type, "self", 3, None, None);
    indexer
        .ingest(&[removed, profile(WORLD, 2, "name-new", "The Reach")])
        .await
        .expect("profile deletion and stale redelivery");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));

    indexer
        .ingest(&[profile(WORLD, 4, "name-restored", "Restored Reach")])
        .await
        .expect("restored profile");
    assert_eq!(ok(&router, &world_path).await["displayName"], "Restored Reach");
    indexer
        .ingest(&[
            space_record(
                &meta(WORLD),
                WORLD,
                profile_type,
                "self",
                5,
                Some("invalid-name"),
                Some(json!({"$type": profile_type, "displayName": 17, "joinPolicy": "invite"})),
            ),
            profile(WORLD, 4, "name-restored", "Restored Reach"),
        ])
        .await
        .expect("invalid newer name and stale redelivery");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));
    indexer
        .ingest(&[profile(WORLD, 6, "name-final", "The Reach")])
        .await
        .expect("corrected profile");
    assert_eq!(ok(&router, &world_path).await["displayName"], "The Reach");

    indexer
        .ingest(&[
            record(
                WORLD,
                "group.opensocial.declaration",
                "self",
                8,
                "foreign-declaration",
                json!({"$type": "group.opensocial.declaration", "meta": meta(other)}),
            ),
            space_record(
                &meta(other),
                WORLD,
                profile_type,
                "self",
                7,
                Some("foreign-space"),
                Some(value("Foreign Space")),
            ),
        ])
        .await
        .expect("foreign meta declaration");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));
    indexer
        .ingest(&[delete(WORLD, "group.opensocial.declaration", "self", 9)])
        .await
        .expect("declaration removed");
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));
    let views = domain_views(&pool).await;
    projection::rebuild(&pool, &archive).await.expect("archive rebuild");
    assert_eq!(domain_views(&pool).await, views);
    assert_eq!(ok(&router, &world_path).await, json!({"did": WORLD}));
}

/// A post becomes visible only when its exact version, author, World and scene agree.
/// Joining on URI alone leaks mismatched, unadmitted or not-yet-arrived content.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn only_matching_admitted_versions_are_public() {
    let (_, _, mut indexer, router) = setup().await;
    let events = vec![
        world(WORLD),
        scene(SCENE),
        admission("good", "good", "good-cid", AUTHOR, SCENE, 0, 1),
        admission("cid", "cid", "other-cid", AUTHOR, SCENE, 0, 2),
        admission("author", "author", "author-cid", "did:plc:someoneelse", SCENE, 0, 3),
        admission("world", "world", "world-cid", AUTHOR, SCENE, 0, 4),
        admission("scene", "scene", "scene-cid", AUTHOR, SCENE, 0, 5),
    ];
    indexer.ingest(&events).await.expect("admissions first");
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
    let value = post_value(WORLD, SCENE, "good");
    indexer
        .ingest(&[
            post("good", 1, "good-cid", value.clone()),
            post("cid", 2, "cid-cid", post_value(WORLD, SCENE, "wrong cid")),
            post("author", 3, "author-cid", post_value(WORLD, SCENE, "wrong author")),
            post(
                "world",
                4,
                "world-cid",
                post_value("did:plc:other", SCENE, "wrong world"),
            ),
            post("scene", 5, "scene-cid", post_value(WORLD, "elsewhere", "wrong scene")),
            post("missing", 6, "missing-cid", post_value(WORLD, SCENE, "not admitted")),
        ])
        .await
        .expect("posts");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("good", "good", "good-cid", 0, 1, &value)])
    );
}

/// An edit does not replace an admitted version until its own admission arrives.
/// A current-record join would silently substitute unadmitted edits.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn edits_keep_the_admitted_bytes_until_superseded() {
    let (_, _, mut indexer, router) = setup().await;
    let old = post_value(WORLD, SCENE, "old");
    let new = post_value(WORLD, SCENE, "new");
    let update = post_edit("p", 2, "new-cid", new.clone());
    indexer
        .ingest(&[
            world(WORLD),
            scene(SCENE),
            post("p", 1, "old-cid", old.clone()),
            admission("old", "p", "old-cid", AUTHOR, SCENE, 0, 1),
            update,
        ])
        .await
        .expect("edit");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("old", "p", "old-cid", 0, 1, &old)])
    );
    let mut edit = admission("new", "p", "new-cid", AUTHOR, SCENE, 0, 1);
    if let Event::Record(r) = &mut edit {
        r.record.as_mut().expect("value")["replaces"] = json!("old-cid");
        r.rev = "3l00000000009".into();
    }
    indexer.ingest(&[edit]).await.expect("edit admission");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("new", "p", "new-cid", 0, 1, &new)])
    );
}

/// A deletion withdraws even the admitted version before a World closing arrives.
/// A scene-only filter would still leak the withdrawn body through exact reads.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn author_deletion_withdraws_all_post_versions_without_a_closing() {
    let (pool, archive, mut indexer, router) = setup().await;
    let original = post_value(WORLD, SCENE, "admitted");
    let first = post("p", 1, "old", original.clone());
    let edit = post_edit("p", 2, "edit", post_value(WORLD, SCENE, "unadmitted"));
    indexer
        .ingest(&[
            scene(SCENE),
            first.clone(),
            admission("a", "p", "old", AUTHOR, SCENE, 0, 1),
            edit,
        ])
        .await
        .expect("admitted post and unadmitted edit");
    let pin = |cid: &str| version(AUTHOR, POST, "p", cid);
    assert_eq!(ok(&router, &pin("old")).await["value"], original);
    indexer
        .ingest(&[delete(AUTHOR, POST, "p", 3), first])
        .await
        .expect("delete and stale redelivery");
    let withdrawn = async || {
        assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
        for cid in ["old", "edit"] {
            assert_eq!(query(&router, &pin(cid)).await.0, StatusCode::NOT_FOUND);
        }
    };
    withdrawn().await;
    projection::rebuild(&pool, &archive)
        .await
        .expect("rebuild after deletion");
    withdrawn().await;

    let replacement = post_value(WORLD, SCENE, "replacement");
    indexer
        .ingest(&[
            post("p", 6, "new", replacement.clone()),
            delete(AUTHOR, POST, "p", 5),
            post("p", 4, "late", post_value(WORLD, SCENE, "also withdrawn")),
        ])
        .await
        .expect("recreation before a late deletion and its post");
    withdrawn().await;
    assert_eq!(query(&router, &pin("late")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(ok(&router, &pin("new")).await["value"], replacement);
}

/// A closing survives deletion, byte-identical recreation and stale deliveries.
/// Deduplicating operations by CID would resurrect the closed place.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn closing_and_recreation_require_a_new_place() {
    let (_, _, mut indexer, router) = setup().await;
    let value = post_value(WORLD, SCENE, "same bytes");
    let original = post("p", 1, "same-cid", value.clone());
    let deletion = delete(AUTHOR, POST, "p", 2);
    indexer
        .ingest(&[
            world(WORLD),
            scene(SCENE),
            original.clone(),
            admission("old", "p", "same-cid", AUTHOR, SCENE, 0, 1),
            deletion.clone(),
        ])
        .await
        .expect("delete");
    let closing = record(
        WORLD,
        CLOSING,
        "close",
        10,
        "close-cid",
        json!({
            "$type": CLOSING, "admission": {"uri": uri(WORLD, ADMISSION, "old"), "cid": "admit-old"},
            "post": {"uri": uri(AUTHOR, POST, "p"), "cid": "same-cid"}, "scene": SCENE,
            "place": {"epoch": 0, "seq": 1}, "createdAt": TIME
        }),
    );
    indexer
        .ingest(&[closing, post("p", 3, "same-cid", value.clone()), original, deletion])
        .await
        .expect("recreate and stale deliveries");
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
    let mut fresh = admission("fresh", "p", "same-cid", AUTHOR, SCENE, 0, 2);
    if let Event::Record(r) = &mut fresh {
        r.rev = "3l00000000011".into();
    }
    indexer.ingest(&[fresh]).await.expect("new admission");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("fresh", "p", "same-cid", 0, 2, &value)])
    );
}

/// Public queries resolve DIDs and handles and paginate in stable key order.
/// Ordering by arrival or timestamp, or emitting a cursor on the last page, loses or repeats rows.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn public_queries_resolve_world_and_paginate_by_scene_and_place() {
    let (_, _, mut indexer, router) = setup().await;
    let mut value_a = post_value(WORLD, SCENE, "first");
    let mut value_b = post_value(WORLD, SCENE, "second");
    let mut value_c = post_value(WORLD, SCENE, "third");
    value_a["createdAt"] = json!("2026-01-03T00:00:00Z");
    value_b["createdAt"] = json!("2026-01-02T00:00:00Z");
    value_c["createdAt"] = json!("2026-01-01T00:00:00Z");
    indexer
        .ingest(&[
            world(WORLD),
            Event::Identity {
                did: WORLD.into(),
                handle: Some("world.test".into()),
            },
            scene("zoo"),
            scene(SCENE),
            scene("alpha"),
            post("c", 1, "cid-c", value_c.clone()),
            post("a", 2, "cid-a", value_a.clone()),
            post("b", 3, "cid-b", value_b.clone()),
            admission("c", "c", "cid-c", AUTHOR, SCENE, 2, 0),
            admission("a", "a", "cid-a", AUTHOR, SCENE, 0, 9),
            admission("b", "b", "cid-b", AUTHOR, SCENE, 1, 0),
        ])
        .await
        .expect("records");
    assert_eq!(
        ok(&router, "/xrpc/at.motet.pilot.getWorld?actor=world.test").await,
        json!({"did": WORLD, "handle": "world.test"})
    );
    assert_eq!(
        ok(&router, &format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}")).await,
        json!({"did": WORLD, "handle": "world.test"})
    );
    assert_eq!(
        ok(&router, "/xrpc/at.motet.pilot.listScenes?actor=world.test&limit=2").await,
        json!({"scenes": [expected_scene("alpha"), expected_scene(SCENE)], "cursor": SCENE})
    );
    assert_eq!(
        ok(
            &router,
            "/xrpc/at.motet.pilot.listScenes?actor=world.test&limit=2&cursor=room"
        )
        .await,
        json!({"scenes": [expected_scene("zoo")]})
    );
    assert_eq!(
        ok(&router, &scene_path("&limit=2")).await,
        json!({
            "world": {"did": WORLD, "handle": "world.test"}, "scene": expected_scene(SCENE),
            "posts": [expected_post("a", "a", "cid-a", 0, 9, &value_a),
                      expected_post("b", "b", "cid-b", 1, 0, &value_b)], "cursor": "1:0"
        })
    );
    assert_eq!(
        ok(&router, &scene_path("&limit=2&cursor=1:0")).await,
        json!({
            "world": {"did": WORLD, "handle": "world.test"}, "scene": expected_scene(SCENE),
            "posts": [expected_post("c", "c", "cid-c", 2, 0, &value_c)]
        })
    );
}

/// Conflicting handle claims cannot redirect readers to an arbitrary World.
/// Stale identity events can leave two DIDs claiming the same case-insensitive handle.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn ambiguous_handles_fail_closed_but_dids_remain_resolvable() {
    let (_, _, mut indexer, router) = setup().await;
    let other = "did:plc:other";
    indexer
        .ingest(&[
            scene(SCENE),
            record(other, SCENES, SCENE, 1, "other-scene", scene_value(SCENE)),
            Event::Identity {
                did: WORLD.into(),
                handle: Some("World.Test".into()),
            },
            Event::Identity {
                did: other.into(),
                handle: Some("world.test".into()),
            },
        ])
        .await
        .expect("conflicting identity events");
    for handle in ["world.test", "WORLD.TEST"] {
        let (status, body) = query(&router, &format!("/xrpc/at.motet.pilot.getWorld?actor={handle}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{handle}: {body}");
        assert_eq!(body["error"], "NotFound");
    }
    assert_eq!(
        ok(&router, &format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}")).await,
        json!({"did": WORLD, "handle": "World.Test"})
    );
    assert_eq!(
        ok(&router, &format!("/xrpc/at.motet.pilot.getWorld?actor={other}")).await,
        json!({"did": other, "handle": "world.test"})
    );
}

/// Unknown targets and invalid bounds never become empty successful pages.
/// Treating missing Worlds as empty or accepting oversized limits hides client errors.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn missing_targets_and_invalid_pagination_are_rejected() {
    let (_, _, mut indexer, router) = setup().await;
    indexer.ingest(&[world(WORLD), scene(SCENE)]).await.expect("records");
    for path in [
        "/xrpc/at.motet.pilot.getWorld?actor=did:plc:unknown",
        "/xrpc/at.motet.pilot.listScenes?actor=did:plc:unknown",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:unknown&scene=room",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=missing",
    ] {
        let (status, body) = query(&router, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(body["error"], "NotFound");
    }
    for path in [
        "/xrpc/at.motet.pilot.listScenes?actor=did:plc:world&limit=0",
        "/xrpc/at.motet.pilot.listScenes?actor=did:plc:world&limit=101",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=room&limit=0",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=room&limit=101",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=room&cursor=-1:0",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=room&cursor=1:9223372036854775808",
        "/xrpc/at.motet.pilot.getScene?actor=did:plc:world&scene=room&cursor=bad",
    ] {
        let (status, body) = query(&router, path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
}

/// Public scenes reveal their World even when its group declaration is private.
/// Requiring a public declaration would make tenor-created Worlds undiscoverable.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn public_scene_discovers_a_world_without_a_declaration() {
    let (_, _, mut indexer, router) = setup().await;
    indexer.ingest(&[scene(SCENE)]).await.expect("public scene");
    assert_eq!(
        ok(&router, &format!("/xrpc/at.motet.pilot.getWorld?actor={WORLD}")).await,
        json!({"did": WORLD})
    );
    assert_eq!(
        ok(&router, &format!("/xrpc/at.motet.pilot.listScenes?actor={WORLD}")).await,
        json!({"scenes": [expected_scene(SCENE)]})
    );
}

/// Unspecified limits cap each public list at 50 and allow a continuation.
/// Fetching all rows or forgetting the extra row defeats the public bound.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn default_pages_are_bounded_for_every_list() {
    let (_, _, mut indexer, router) = setup().await;
    let mut events = vec![world(WORLD), scene(SCENE)];
    for n in 0..51 {
        let key = format!("k{n:02}");
        events.push(scene(&key));
        events.push(post(&key, n + 1, &format!("cid-{key}"), post_value(WORLD, SCENE, &key)));
        events.push(admission(&key, &key, &format!("cid-{key}"), AUTHOR, SCENE, 0, n));
    }
    indexer.ingest(&events).await.expect("records");
    let scenes = ok(&router, &format!("/xrpc/at.motet.pilot.listScenes?actor={WORLD}")).await;
    assert_eq!(scenes["scenes"].as_array().expect("scenes").len(), 50);
    assert_eq!(scenes["cursor"], "k49");
    let posts = ok(&router, &scene_path("")).await;
    assert_eq!(posts["posts"].as_array().expect("posts").len(), 50);
    assert_eq!(posts["cursor"], "0:49");
}

/// Another World's records cannot add or close posts in this World's scene.
/// Joining on scene key or admission reference without the World DID crosses tenants.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn foreign_world_records_cannot_change_a_scene() {
    let (_, _, mut indexer, router) = setup().await;
    let value = post_value(WORLD, SCENE, "ours");
    let own = admission("own", "p", "cid-p", AUTHOR, SCENE, 0, 1);
    indexer
        .ingest(&[world(WORLD), scene(SCENE), post("p", 1, "cid-p", value.clone()), own])
        .await
        .expect("own records");
    let before = ok(&router, &scene_path("")).await;
    let foreign = "did:plc:foreign";
    let foreign_scene = record(foreign, SCENES, SCENE, 1, "foreign-scene", scene_value(SCENE));
    let mut foreign_admission = admission("foreign", "p", "cid-p", AUTHOR, SCENE, 0, 2);
    if let Event::Record(r) = &mut foreign_admission {
        r.did = foreign.into();
    }
    let foreign_closing = record(
        foreign,
        CLOSING,
        "foreign-close",
        3,
        "foreign-close-cid",
        json!({
            "$type": CLOSING, "admission": {"uri": uri(WORLD, ADMISSION, "own"), "cid": "admit-own"},
            "post": {"uri": uri(AUTHOR, POST, "p"), "cid": "cid-p"}, "scene": SCENE,
            "place": {"epoch": 0, "seq": 1}, "createdAt": TIME
        }),
    );
    indexer
        .ingest(&[foreign_scene, foreign_admission, foreign_closing])
        .await
        .expect("foreign records");
    assert_eq!(ok(&router, &scene_path("")).await, before);
    assert_eq!(
        before["posts"],
        json!([expected_post("own", "p", "cid-p", 0, 1, &value)])
    );
}

/// A newer admission reserves its place even before its post version arrives.
/// Ranking only joined posts would incorrectly revive the superseded version.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn missing_new_version_does_not_revive_superseded_admission() {
    let (_, _, mut indexer, router) = setup().await;
    let old = post_value(WORLD, SCENE, "old");
    let new = post_value(WORLD, SCENE, "new");
    indexer
        .ingest(&[
            world(WORLD),
            scene(SCENE),
            post("p", 1, "old-cid", old.clone()),
            admission("old", "p", "old-cid", AUTHOR, SCENE, 0, 1),
        ])
        .await
        .expect("old admission");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("old", "p", "old-cid", 0, 1, &old)])
    );
    let mut newer = admission("new", "p", "new-cid", AUTHOR, SCENE, 0, 1);
    if let Event::Record(r) = &mut newer {
        r.rev = "3l00000000009".into();
        r.record.as_mut().expect("admission value")["replaces"] = json!("old-cid");
    }
    indexer.ingest(&[newer]).await.expect("new admission");
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
    let update = post_edit("p", 2, "new-cid", new.clone());
    indexer.ingest(&[update]).await.expect("new version");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("new", "p", "new-cid", 0, 1, &new)])
    );
}

/// Invalid place values cannot break scene reads or admit content.
/// Casting malformed JSON directly can abort the whole query or truncate a fraction.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn invalid_places_do_not_break_or_leak_into_scene_reads() {
    let (_, _, mut indexer, router) = setup().await;
    let value = post_value(WORLD, SCENE, "valid");
    let mut events = vec![
        world(WORLD),
        scene(SCENE),
        post("good", 1, "good-cid", value.clone()),
        admission("good", "good", "good-cid", AUTHOR, SCENE, 0, 1),
    ];
    for (n, place) in [
        json!({"epoch": -1, "seq": 0}),
        json!({"epoch": 0, "seq": 9_223_372_036_854_775_808_u64}),
        json!({"epoch": 1.5, "seq": 0}),
        json!({"epoch": 0, "seq": "2"}),
        json!({"epoch": 0}),
        json!("not a place"),
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("bad{n}");
        let cid = format!("cid-{key}");
        events.push(post(
            &key,
            2 + u32::try_from(n).expect("small index"),
            &cid,
            post_value(WORLD, SCENE, &key),
        ));
        let mut bad = admission(
            &key,
            &key,
            &cid,
            AUTHOR,
            SCENE,
            0,
            10 + u32::try_from(n).expect("small index"),
        );
        if let Event::Record(r) = &mut bad {
            r.record.as_mut().expect("admission value")["place"] = place;
        }
        events.push(bad);
    }
    indexer.ingest(&events).await.expect("invalid records are archived");
    assert_eq!(
        ok(&router, &scene_path("")).await["posts"],
        json!([expected_post("good", "good", "good-cid", 0, 1, &value)])
    );
}

/// Unknown fields in a valid closing do not prevent it closing its admission.
/// Comparing entire place objects would leave closed posts visible after extensions.
#[tokio::test]
#[ignore = "integration: needs PostgreSQL and S3 (devenv up)"]
async fn closing_with_an_extended_place_still_closes_the_admission() {
    let (_, _, mut indexer, router) = setup().await;
    indexer
        .ingest(&[
            world(WORLD),
            scene(SCENE),
            post("p", 1, "cid-p", post_value(WORLD, SCENE, "closed")),
            admission("a", "p", "cid-p", AUTHOR, SCENE, 0, 1),
        ])
        .await
        .expect("admission");
    let closing = record(
        WORLD,
        CLOSING,
        "close",
        10,
        "close-cid",
        json!({
            "$type": CLOSING, "admission": {"uri": uri(WORLD, ADMISSION, "a"), "cid": "admit-a"},
            "post": {"uri": uri(AUTHOR, POST, "p"), "cid": "cid-p"}, "scene": SCENE,
            "place": {"epoch": 0, "seq": 1, "extension": "ignored"}, "createdAt": TIME
        }),
    );
    indexer.ingest(&[closing]).await.expect("closing");
    assert_eq!(ok(&router, &scene_path("")).await["posts"], json!([]));
}
