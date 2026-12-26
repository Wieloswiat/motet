use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use motet_rules::Did;
use motet_tenor::deletion::purge_deleted;
use motet_tenor::event::{Event, Sequenced};
use motet_tenor::identity::Hosting;
use motet_tenor::spaces;
use motet_tenor::store::keys;
use motet_tenor::world::WorldInfo;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{CONTROLS, Fixture, GM, OPEN, OPEN_MEMBERS, OWNER, PLAYER, STRANGER, WORLD, private_input, response};

const METHOD: &str = "at.motet.pilot.play.deleteWorld";
const MANAGE: &str = "at.motet.pilot.play.manageWorld";
const MEMBERSHIP: &str = "at.motet.pilot.play.membership";

async fn delete(f: &Fixture, actor: &str) -> (StatusCode, Value) {
    f.post(METHOD, json!({"world": WORLD}), actor).await
}

async fn sync(f: &Fixture, query: &str) -> (StatusCode, Value) {
    let request = Request::get(format!("/xrpc/com.atproto.sync.{query}"))
        .body(Body::empty())
        .expect("sync request");
    response(f.router().oneshot(request).await.expect("sync response")).await
}

async fn rows(f: &Fixture) -> Vec<(bytes::Bytes, bytes::Bytes)> {
    f.handle()
        .reader()
        .scan(b"", None, usize::MAX)
        .await
        .expect("complete shard state")
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle.as_bytes())
}

/// Use every kind of storage that names a World before removing it.
async fn play(f: &Fixture, members_only: bool) {
    if members_only {
        super::member_characters::create(f, PLAYER, "Ferryman").await;
        f.open_members(private_input("open"), &f.token(GM, WORLD, OPEN_MEMBERS))
            .await
            .expect("members scene opens");
    } else {
        let open = json!({"world":WORLD, "op":"open", "title":"The hidden quay", "cast":[PLAYER]});
        let (status, scene) = f.post(OPEN, open, GM).await;
        assert_eq!(status, StatusCode::OK, "{scene}");
        let scene = scene.get("scene").and_then(Value::as_str).expect("scene key");
        f.admit(scene, PLAYER, "published").await;
        motet_tenor::publication::drain(f.handle()).await.expect("publication");
        f.admit(scene, PLAYER, "queued").await;
    }
    let (status, settings) = f.post(MANAGE, json!({"world":WORLD, "action":"get"}), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    let save = json!({"world":WORLD, "action":"save", "op":"save", "revision":settings.get("revision"),
        "details":{"displayName":"The hidden quay", "joinPolicy":"invite", "config":{}}});
    let (status, saved) = f.post(MANAGE, save, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let invite = json!({"world":WORLD, "action":"invite", "op":"invite", "member":STRANGER});
    let (status, invited) = f.post(MEMBERSHIP, invite, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{invited}");
}

/// A key family missing from the purge would keep a deleted World's data, and
/// a restart that replays its commands would bring the World back.
#[tokio::test]
async fn deletion_survives_restart_and_leaves_no_world_data() {
    for members_only in [false, true] {
        let mut f = if members_only {
            Fixture::with_scene_policy(true).await
        } else {
            Fixture::public().await
        };
        f.members_play = members_only;
        play(&f, members_only).await;
        for actor in [GM, PLAYER, STRANGER] {
            assert_eq!(delete(&f, actor).await.0, StatusCode::FORBIDDEN);
        }
        let events = f
            .handle()
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("firehose")
            .len();

        assert_eq!(delete(&f, OWNER).await.0, StatusCode::OK);
        // The World is gone before any purge, and also after a crash before one.
        for restarted in [false, true] {
            if restarted {
                f.reopen().await;
            }
            let (status, account) = sync(&f, &format!("getRepoStatus?did={WORLD}")).await;
            assert_eq!(status, StatusCode::OK, "{account}");
            assert_eq!(account, json!({"did":WORLD, "active":false, "status":"deleted"}));
            assert_eq!(sync(&f, "listRepos").await.1["repos"], json!([]));
            assert_eq!(
                sync(&f, &format!("getLatestCommit?did={WORLD}")).await.0,
                StatusCode::NOT_FOUND
            );
            assert!(!f.controls(WORLD, &f.token(GM, WORLD, CONTROLS)).await.0.is_success());
            let get = json!({"world":WORLD, "action":"get"});
            assert_eq!(f.post(MANAGE, get, OWNER).await.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(delete(&f, GM).await.0, StatusCode::FORBIDDEN);
        assert_eq!(delete(&f, OWNER).await.0, StatusCode::OK, "a lost reply can be retried");

        purge_deleted(f.handle()).await.expect("purge");
        f.reopen().await;
        let mut stored = 0;
        for (key, value) in rows(&f).await {
            assert!(!contains(&value, "hidden quay"), "{}", key.escape_ascii());
            if key.starts_with(keys::EVENTS) {
                stored += 1;
                let event: Sequenced = serde_json::from_slice(&value).expect("event");
                assert!(matches!(event.event, Event::Account { active: false, .. }), "{event:?}");
            } else if contains(&key, WORLD) || contains(&value, WORLD) {
                // Issued credentials expire on their own. The address stays reserved.
                let world = Did::new(WORLD);
                assert!(
                    key == format!("w/{WORLD}/deleted").as_bytes()
                        || key == keys::handle("fixture.motet.test")
                        || key.starts_with(&keys::space_credentials(&world)),
                    "left behind: {}",
                    key.escape_ascii()
                );
            }
        }
        assert_eq!(stored, events + 1, "the firehose keeps its sequence");
        assert_eq!(delete(&f, OWNER).await.0, StatusCode::OK);
    }
}

/// An operator must be able to remove a World whose owner is gone or whose
/// settings no longer load. A GM with every grant must not.
#[tokio::test]
async fn operators_can_delete_a_world_that_its_owner_cannot_open() {
    struct Break;
    impl motet_tenor::shard::Op for Break {
        type Output = ();
        type Error = spaces::SpaceError;
        async fn run(self, txn: &mut motet_tenor::shard::Txn<'_>) -> Result<(), spaces::SpaceError> {
            let world = Did::new(WORLD);
            let meta = spaces::world_space(&world, spaces::META)?;
            for (key, _) in txn.scan(&keys::space_records(&world, &meta, None), usize::MAX).await? {
                txn.delete(key.into());
            }
            Ok(())
        }
    }
    let mut f = Fixture::public().await;
    f.handle().run(Break).await.expect("writer").expect("broken World");
    let get = json!({"world":WORLD, "action":"get"});
    assert!(!f.post(MANAGE, get, OWNER).await.0.is_success());
    assert_eq!(delete(&f, STRANGER).await.0, StatusCode::FORBIDDEN);
    f.hosting = Arc::new(
        Hosting::new(
            &"https://tenor.motet.test".parse().expect("tenor origin"),
            vec![".motet.test".into()],
            f.plc.origin().into(),
            f.fetcher.clone(),
            Vec::new(),
        )
        .expect("hosting configuration")
        .with_operators(vec![Did::new(STRANGER)]),
    );
    assert_eq!(delete(&f, GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(delete(&f, STRANGER).await.0, StatusCode::OK);
    let info: Option<WorldInfo> = motet_tenor::world::get(f.handle().reader(), &Did::new(WORLD))
        .await
        .expect("World lookup");
    assert!(info.is_none());
}
