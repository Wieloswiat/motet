use super::*;

mod waits;

const ACTOR: &str = "did:web:player.test";
const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const SCENE: &str = "3k5c5oqqa2222";
const FIRST: &str = "3k5c5oqqa2223";
const NEXT: &str = "3k5c5oqqa2224";

fn row(scene: &str, generation: &str) -> Value {
    json!({
        "scene":scene, "generation":generation,
        "space":format!("at:space/{WORLD}/at.motet.pilot.space.membersScene/{scene}"),
        "latest":{"epoch":1,"seq":5}, "yourTurn":false
    })
}

fn request() -> tenor::MemberActivityInput {
    tenor::MemberActivityInput {
        world: WORLD.into(),
        cursor: None,
        extra: serde_json::Map::new(),
    }
}

fn session() -> SessionRef {
    SessionRef::from_db(&[1; 32]).unwrap()
}

fn page(entries: Value) -> Value {
    let mut body = json!({ "world": WORLD, "actor": ACTOR });
    body["entries"] = entries;
    body
}

/// Dispatch uses the presence of a choice. Ignoring the action could turn a
/// read-only activity check into a request to reserve the only scene slot.
#[test]
fn a_list_request_cannot_select_a_scene_by_appending_a_choice() {
    let decode = |body: &Value| {
        command(&Input {
            body: serde_json::to_vec(body).unwrap().into(),
            ..Input::default()
        })
    };
    let mut body = json!({"actor":ACTOR, "world":WORLD, "action":"list"});
    assert!(decode(&body).is_ok());
    body["choice"] = json!("f".repeat(64));
    assert!(decode(&body).is_err());
    body["action"] = json!("select");
    assert!(decode(&body).is_ok());
    body["cursor"] = Value::Null;
    assert!(decode(&body).is_err());
}

/// A stale button cannot switch sessions or select a replacement with the
/// same key. Binding the whole activity snapshot would also break on each post.
#[test]
fn a_choice_survives_new_posts_but_not_a_replacement_or_different_reader() {
    let mut reply = page(json!([row(SCENE, FIRST)]));
    let resolve = |value: &Value, request: &tenor::MemberActivityInput, reader| {
        Page::checked(value.clone(), request, ACTOR, reader).unwrap()
    };
    let listed = resolve(&reply, &request(), session());
    let entry = &listed.scenes[0].entry;
    let select = |value: &Value| resolve(value, &request(), session()).choice(&entry.choice);
    reply["entries"][0]["latest"]["seq"] = json!(6);
    let choice = SceneSelection::from_activity(select(&reply).unwrap());
    let (owner, space, generation) = choice.consent_target().unwrap();
    assert_eq!(owner, session());
    assert_eq!(space.space_key.as_str(), SCENE);
    assert_eq!(generation.unwrap().encode(), FIRST);
    let other = SessionRef::from_db(&[2; 32]).unwrap();
    assert!(resolve(&reply, &request(), other).choice(&entry.choice).is_err());
    let later = tenor::MemberActivityInput {
        cursor: Some("later".into()),
        ..request()
    };
    assert!(resolve(&reply, &later, session()).choice(&entry.choice).is_err());
    assert!(resolve(&reply, &request(), session()).choice(&entry.code).is_err());
    reply["entries"][0]["generation"] = json!(NEXT);
    assert!(select(&reply).is_err());
    reply["entries"][0]["generation"] = json!(FIRST);
    reply["entries"][0]["label"] = json!("A different table");
    assert!(select(&reply).is_err());
}

/// Reject the whole page on a crossed account or Space. A permissive relay
/// could also forward an added title or expose another player's deadline.
#[test]
fn only_an_exact_readers_bounded_activity_can_reach_the_browser() {
    let valid = page(json!([row(SCENE, FIRST)]));
    let check = |value| Page::checked(value, &request(), ACTOR, session());
    assert!(check(valid.clone()).is_ok());
    for (field, value) in [
        ("/actor", json!("did:web:another.test")),
        ("/world", json!("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa")),
        ("/entries/0/scene", json!(NEXT)),
        ("/entries/0/latest/seq", json!(MAX_PLAY_SEQUENCE + 1)),
        ("/entries/0/latest/epoch", json!(-1)),
        ("/entries/0/yourTurn", json!(true)),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(field).unwrap() = value;
        assert!(check(bad).is_err());
    }
    for (field, value) in [
        ("title", "Not a label"),
        ("dueAt", "2026-12-27T18:45:00Z"),
        ("label", "\n"),
    ] {
        let mut bad = valid.clone();
        bad["entries"][0][field] = json!(value);
        assert!(check(bad).is_err());
    }
    assert!(check(page(json!([row(SCENE, FIRST), row(SCENE, NEXT)]))).is_err());
}

/// A recheck can return different positions. Matching by count alone would
/// attach a bookmark to the wrong generation and release a different label.
#[test]
fn a_mark_must_still_belong_to_the_same_choice_at_release() {
    let checked = |entry| Page::checked(page(json!([entry])), &request(), ACTOR, session()).unwrap();
    let first = checked(row(SCENE, FIRST));
    let list = |entry| first.list(checked(entry), vec![Some(Place { epoch: 1, seq: 5 })]);
    let mut changed = row(SCENE, FIRST);
    changed["latest"]["seq"] = json!(6);
    changed["yourTurn"] = json!(true);
    changed["dueAt"] = json!("2027-01-03T18:45:00Z");
    let entries = list(changed.clone()).unwrap().entries.unwrap();
    assert!(entries[0].unread && entries[0].your_turn);
    changed["label"] = json!("Replacement label");
    for different in [changed, row(SCENE, NEXT), row(NEXT, FIRST)] {
        assert!(list(different).is_err());
    }
}

/// Reading activity must not mark anything. Omitting the generation would
/// hide the replacement scene, and comparing seq alone would miss recovery.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_same_readers_mark_in_this_incarnation_can_hide_a_new_place() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [4; 32]);
    let mut first = row(SCENE, FIRST);
    first["yourTurn"] = json!(true);
    first["dueAt"] = json!("2026-12-27T18:45:00Z");
    let second = row(FIRST, NEXT);
    let list = async |first: &Value| {
        let value = page(json!([first, second]));
        let page = Page::checked(value.clone(), &request(), ACTOR, session()).unwrap();
        let marks = page.marks(&pool, &store).await.unwrap();
        let current = Page::checked(value, &request(), ACTOR, session()).unwrap();
        let response = page.list(current, marks).unwrap();
        serde_json::to_value(response).unwrap()
    };
    let save = async |row: &Value, actor: &str, generation: &str| {
        let key = store.progress_id(
            actor,
            row["space"].as_str().unwrap(),
            Tid::decode(generation).unwrap().as_u64(),
        );
        let sealed = store.seal_progress(&key, Place { epoch: 1, seq: 5 }).unwrap();
        sqlx::query("INSERT INTO service.members_scene_progress(key_id, sealed) VALUES ($1, $2)")
            .bind(key.as_slice())
            .bind(sealed)
            .execute(&pool)
            .await
            .unwrap();
    };
    save(&second, ACTOR, NEXT).await;
    save(&first, ACTOR, NEXT).await;
    save(&first, "did:web:other.test", FIRST).await;
    for _ in 0..2 {
        let reply = list(&first).await;
        assert_eq!(reply["entries"][0]["unread"], true);
        assert_eq!(reply["entries"][1]["unread"], false);
        assert_eq!(reply["entries"][0]["dueAt"], first["dueAt"]);
        let wire = reply.to_string();
        assert!(!wire.contains(SCENE));
        assert!(!wire.contains(FIRST));
        assert!(reply["entries"][0].get("latest").is_none());
    }
    save(&first, ACTOR, FIRST).await;
    assert_eq!(list(&first).await["entries"][0]["unread"], false);
    first["latest"] = json!({"epoch":2,"seq":0});
    assert_eq!(list(&first).await["entries"][0]["unread"], true);
}
