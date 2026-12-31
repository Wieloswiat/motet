//! History is a read of one admitted version, not an archive lookup by CID.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use motet_appview::api::{self, State};
use motet_appview::archive::Archive;
use motet_appview::event::Event;
use motet_appview::indexer::Indexer;
use motet_appview::projection;
use motet_xrpc::Caller;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt as _;

use super::{
    ADMISSION, AUTHOR, CLOSING, POST, SCENE, TIME, WORLD, delete, inactive, post, post_edit, post_value, record, scene,
    setup_with, support, uri,
};

const BOB: &str = "did:web:bob.example";
const READER: &str = "did:web:reader.example";
const REVIEWER: &str = "did:plc:abcdefghijklmnopqrstuvwz";

struct Browser {
    router: Router,
    cookie: String,
}

impl Browser {
    async fn signed_in(pool: &PgPool) -> Self {
        let auth = support::oauth(pool.clone());
        let authenticate = auth.authenticate(Arc::new(|_| Box::pin(async { Ok(Caller::Anonymous) })));
        let state = State {
            pool: pool.clone(),
            auth,
            client: support::client(),
        };
        let router = api::served_router(
            Arc::new(state),
            authenticate,
            motet_xrpc::limits::Limits::new(4, 1, Duration::from_secs(30), None),
            None,
            "/unused".into(),
            None,
            Arc::new(motet_appview::moderation::Moderators::new(REVIEWER).expect("report reviewer")),
        )
        .expect("served AppView router");
        Self {
            router,
            cookie: super::browser_cookie(pool, READER).await,
        }
    }

    async fn call(&self, form: &Value, account: &str, status: StatusCode) -> Value {
        self.procedure("postHistory", form, account, status).await
    }

    async fn procedure(&self, method: &str, form: &Value, account: &str, status: StatusCode) -> Value {
        let request = Request::post(format!("/xrpc/at.motet.pilot.{method}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, support::ORIGIN)
            .header(header::COOKIE, &self.cookie)
            .header("X-Motet-Account", account)
            .body(Body::from(form.to_string()))
            .expect("valid request");
        let response = self.router.clone().oneshot(request).await.expect("infallible router");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        let actual = response.status();
        let body = to_bytes(response.into_body(), 100_000).await.expect("bounded response");
        let value = serde_json::from_slice(&body).expect("response is JSON");
        assert_eq!(actual, status, "{value}");
        value
    }

    async fn read(&self, form: &Value) -> Value {
        self.call(form, READER, StatusCode::OK).await
    }

    async fn missing(&self, form: &Value) -> Value {
        self.call(form, READER, StatusCode::NOT_FOUND).await
    }
}

fn pin(key: &str) -> Value {
    json!({"uri": uri(WORLD, ADMISSION, key), "cid": format!("admit-{key}")})
}

fn request(key: &str, mode: &str) -> Value {
    json!({"actor":READER, "world":WORLD, "scene":SCENE, "admission":pin(key), "mode":mode})
}

fn decision(key: &str, rev: u32, cid: &str, replaces: Option<&str>, seq: u32) -> Event {
    let mut value = json!({
        "$type":ADMISSION, "scene":SCENE, "author":AUTHOR,
        "post":{"uri":uri(AUTHOR,POST,"p"), "cid":cid}, "place":{"epoch":1,"seq":seq},
        "authorityRev":1, "createdAt":TIME
    });
    if let Some(previous) = replaces {
        value
            .as_object_mut()
            .expect("admission record")
            .insert("replaces".into(), json!(previous));
    }
    record(WORLD, ADMISSION, key, rev, &format!("admit-{key}"), value)
}

async fn history() -> (PgPool, Archive, Indexer, Browser) {
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let (pool, archive, mut indexer, _) = setup_with(archive).await;
    let reader = Browser::signed_in(&pool).await;
    let mut answer = post_value(WORLD, SCENE, "Bob answered");
    answer
        .as_object_mut()
        .expect("reply post")
        .insert("reply".into(), json!({"uri":uri(AUTHOR,POST,"p"),"cid":"A"}));
    let reply = record(
        WORLD,
        ADMISSION,
        "reply",
        4,
        "admit-reply",
        json!({
            "$type":ADMISSION, "scene":SCENE, "author":BOB,
            "post":{"uri":uri(BOB,POST,"r"), "cid":"R"}, "place":{"epoch":1,"seq":2},
            "authorityRev":1, "createdAt":TIME
        }),
    );
    indexer
        .ingest(&[
            scene(SCENE),
            decision("a", 3, "A", None, 1),
            reply,
            record(BOB, POST, "r", 1, "R", answer),
            post("p", 1, "A", post_value(WORLD, SCENE, "Original sentence")),
            decision("b", 5, "B", Some("A"), 1),
        ])
        .await
        .expect("index the original, reply and edit admission");
    (pool, archive, indexer, reader)
}

/// Ranking after the body join revives A while B is missing. Paging by CID
/// loses the first A when Alice changes back. Neither mistake survives replay.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn reply_and_earlier_versions_follow_decisions_even_when_the_same_words_return() {
    let (pool, archive, mut indexer, reader) = history().await;
    let reply = request("reply", "reply");
    let unavailable = reader.missing(&request("never", "reply")).await;
    assert_eq!(reader.missing(&reply).await, unavailable);
    indexer
        .ingest(&[
            decision("c", 6, "A", Some("B"), 1),
            post_edit("p", 3, "A", post_value(WORLD, SCENE, "Original sentence")),
            post_edit("p", 4, "D", post_value(WORLD, SCENE, "Unadmitted")),
            post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction")),
            decision("b", 5, "B", Some("A"), 1),
        ])
        .await
        .unwrap();
    let earlier = request("c", "earlier");
    let mut page = earlier.clone();
    let answered = reader.read(&reply).await;
    assert_eq!(answered["post"]["value"]["body"], "Original sentence");
    assert_eq!(answered["post"]["admission"], pin("a"));
    assert!(answered.get("before").is_none());
    let edit = reader.read(&earlier).await;
    assert_eq!(edit["post"]["value"]["body"], "Correction");
    assert_eq!(edit["before"], pin("b"));
    page["before"] = edit["before"].clone();
    assert_eq!(reader.read(&page).await, answered);
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(reader.read(&reply).await, answered);
    assert_eq!(reader.read(&earlier).await, edit);
    assert_eq!(reader.read(&page).await, answered);
    page["before"]["cid"] = json!("admit-a");
    assert_eq!(reader.missing(&page).await, unavailable);
    assert_eq!(reader.missing(&request("b", "earlier")).await, unavailable);
    indexer.ingest(&[decision("duplicate", 7, "A", None, 3)]).await.unwrap();
    assert_eq!(reader.missing(&reply).await, unavailable);
}

/// A legacy edit can name another version that was already visible when
/// Bob wrote. Checking only the reply date would silently redirect the reader.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_original_reply_pin_can_survive_an_edit() {
    let (pool, archive, mut indexer, reader) = history().await;
    let answer = |rev, cid: &str, target: &str| {
        let mut value = post_value(WORLD, SCENE, cid);
        value["reply"] = json!({"uri":uri(AUTHOR, POST, "p"), "cid":target});
        record(BOB, POST, "another", rev, cid, value)
    };
    let admission = |rev, key: &str, cid: &str, replaces: Option<&str>| {
        let mut value = json!({
            "$type":ADMISSION, "scene":SCENE, "author":BOB,
            "post":{"uri":uri(BOB,POST,"another"), "cid":cid}, "place":{"epoch":1,"seq":3},
            "authorityRev":1, "createdAt":TIME
        });
        if let Some(previous) = replaces {
            value["replaces"] = json!(previous);
        }
        record(WORLD, ADMISSION, key, rev, &format!("admit-{key}"), value)
    };
    indexer
        .ingest(&[
            post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction")),
            admission(6, "first", "X", None),
            answer(3, "Y", "B"),
            admission(7, "edit", "Y", Some("X")),
        ])
        .await
        .unwrap();
    let edited = request("edit", "reply");
    reader.missing(&edited).await;
    indexer.ingest(&[answer(2, "X", "B")]).await.unwrap();
    assert_eq!(reader.read(&edited).await["post"]["cid"], "B");
    indexer
        .ingest(&[answer(4, "Z", "A"), admission(8, "redirect", "Z", Some("Y"))])
        .await
        .unwrap();
    let redirect = request("redirect", "reply");
    reader.missing(&redirect).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    reader.missing(&redirect).await;
}

/// Missing or filtered answers look identical. In particular a visible correction
/// must not authorize its hidden predecessor, even with a once-valid cursor.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn current_visibility_does_not_authorize_an_earlier_version() {
    let (pool, archive, mut indexer, reader) = history().await;
    let mut correction = post_value(WORLD, SCENE, "Correction");
    correction["images"] = json!([{"alt":"Café"}]);
    indexer
        .ingest(&[
            post_edit("p", 2, "B", correction),
            decision("c", 6, "C", Some("B"), 1),
            post_edit("p", 3, "C", post_value(WORLD, SCENE, "Final")),
        ])
        .await
        .unwrap();
    let earlier = request("c", "earlier");
    let mut page = earlier.clone();
    page["before"] = reader.read(&earlier).await["before"].clone();
    let reply = request("reply", "reply");
    let denied = reader.missing(&request("never", "reply")).await;
    for word in ["original", "Bob", "Room", "Final", "CAFE\u{301}"] {
        sqlx::query(
            "INSERT INTO service.moderation_safety VALUES ($1, gen_random_uuid(), '{}', '{}', ARRAY[$2], 'hide', 'warn') \
             ON CONFLICT (actor) DO UPDATE SET revision = excluded.revision, words = excluded.words",
        ).bind(READER).bind(word).execute(&pool).await.unwrap();
        assert_eq!(reader.missing(&reply).await, denied);
        match word {
            "original" => {
                assert!(reader.read(&earlier).await.get("before").is_none());
                assert_eq!(reader.missing(&page).await, denied);
            }
            "Bob" => assert_eq!(reader.read(&page).await["post"]["cid"], "A"),
            _ => assert_eq!(reader.missing(&earlier).await, denied),
        }
    }
    sqlx::query("DELETE FROM service.moderation_safety")
        .execute(&pool)
        .await
        .unwrap();
    indexer.ingest(&[inactive(BOB)]).await.unwrap();
    assert_eq!(reader.missing(&reply).await, denied);
    assert_eq!(reader.read(&page).await["post"]["cid"], "A");
    let closed = record(
        WORLD,
        CLOSING,
        "withdraw",
        7,
        "closed",
        json!({
            "$type": CLOSING, "admission":pin("c"), "scene":SCENE, "place":{"epoch":1,"seq":1},
            "post":{"uri":uri(AUTHOR,POST,"p"),"cid":"C"}, "createdAt":TIME
        }),
    );
    indexer.ingest(&[closed]).await.unwrap();
    assert_eq!(reader.missing(&page).await, denied);
    projection::rebuild(&pool, &archive).await.unwrap();
    assert_eq!(reader.missing(&earlier).await, denied);
}

/// The same bytes must not reconnect an old reply after withdrawal. Joining
/// by the live post URI and CID alone would revive that link on replay too.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn identical_recreation_does_not_restore_a_withdrawn_reply_target() {
    let (pool, archive, mut indexer, reader) = history().await;
    let edit = post_value(WORLD, SCENE, "Correction");
    indexer.ingest(&[post_edit("p", 2, "B", edit.clone())]).await.unwrap();
    let earlier = request("b", "earlier");
    let reply = request("reply", "reply");
    assert_eq!(reader.read(&earlier).await, reader.read(&reply).await);
    indexer
        .ingest(&[
            delete(AUTHOR, POST, "p", 3),
            post("p", 4, "A", post_value(WORLD, SCENE, "Original sentence")),
            post_edit("p", 5, "B", edit),
        ])
        .await
        .unwrap();
    reader.missing(&earlier).await;
    reader.missing(&reply).await;
    projection::rebuild(&pool, &archive).await.unwrap();
    reader.missing(&reply).await;
    reader.missing(&earlier).await;
}

/// A matching post CID alone must not authorize an edit that names another
/// decision. A new client could otherwise follow a stale legacy predecessor.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn new_edits_must_name_the_previous_admission_and_post() {
    let (_, _, mut indexer, reader) = history().await;
    indexer
        .ingest(&[post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction"))])
        .await
        .unwrap();
    let reply = request("reply", "reply");
    assert_eq!(reader.read(&reply).await["post"]["cid"], "A");
    let edit = |key, rev, cid, replaces| {
        let mut value = post_value(WORLD, SCENE, cid);
        value["previousAdmission"] = pin("b");
        let mut admission = decision(key, rev, cid, Some(replaces), 1);
        if let Event::Record(record) = &mut admission {
            record.record.as_mut().unwrap()["previousAdmission"] = pin("b");
        }
        [post_edit("p", rev, cid, value), admission]
    };
    indexer.ingest(&edit("c", 6, "C", "B")).await.unwrap();
    assert_eq!(reader.read(&request("c", "earlier")).await["post"]["cid"], "B");
    indexer.ingest(&edit("d", 7, "D", "C")).await.unwrap();
    reader.missing(&request("d", "earlier")).await;
    reader.missing(&reply).await;
}

/// Looking up the requested CID directly could skip a labelled revision
/// in the middle of the chain, or confirm it through a continuation cursor.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_label_on_an_intermediate_version_stops_the_walk() {
    let (_, _, mut indexer, reader) = history().await;
    let mut hidden = post_value(WORLD, SCENE, "Not for everyone");
    hidden["labels"] = json!({"values":[{"val":"spoiler"}]});
    indexer
        .ingest(&[
            post_edit("p", 2, "B", hidden),
            decision("c", 6, "C", Some("B"), 1),
            post_edit("p", 3, "C", post_value(WORLD, SCENE, "Correction")),
            decision("d", 7, "D", Some("C"), 1),
            post_edit("p", 4, "D", post_value(WORLD, SCENE, "Last version")),
        ])
        .await
        .unwrap();
    let mut earlier = request("d", "earlier");
    assert!(reader.read(&earlier).await.get("before").is_none());
    earlier["before"] = pin("c");
    reader.missing(&earlier).await;
    reader.missing(&request("reply", "reply")).await;
}

async fn wait_for_reader(pool: &PgPool, blocker: i32) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() \
                   AND wait_event_type = 'Lock' AND $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(blocker)
            .fetch_one(pool)
            .await
            .expect("query reader lock contention");
            if waiting {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the request reached the row lock");
}

/// A report on an earlier version can outlive the reviewer's access. A
/// session check after committing would deny the reply but close the case.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn signing_out_while_waiting_to_review_an_earlier_version_keeps_the_case_open() {
    let (pool, _, mut indexer, reader) = history().await;
    indexer
        .ingest(&[post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction"))])
        .await
        .unwrap();
    let earlier = reader.read(&request("b", "earlier")).await;
    let id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO service.platform_reports (id, reporter, op, subject, uri, cid, reason) \
         VALUES (gen_random_uuid(), $1, gen_random_uuid(), $2, $3, $4, 'rules') RETURNING id",
    )
    .bind(READER)
    .bind(AUTHOR)
    .bind(earlier["post"]["uri"].as_str().unwrap())
    .bind(earlier["post"]["cid"].as_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let reviewer = Browser {
        router: reader.router,
        cookie: super::browser_cookie(&pool, REVIEWER).await,
    };
    let mut tx = pool.begin().await.unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid() FROM service.platform_reports WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let decision = json!({"actor":REVIEWER, "action":"resolve", "id":id});
    tokio::join!(
        reviewer.procedure("moderation", &decision, REVIEWER, StatusCode::UNAUTHORIZED),
        async {
            wait_for_reader(&pool, blocker).await;
            sqlx::query("UPDATE service.oauth_sessions SET revoked = true")
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    );
    let signed_in = Browser {
        router: reviewer.router,
        cookie: super::browser_cookie(&pool, REVIEWER).await,
    };
    let read = json!({"actor":REVIEWER, "action":"read", "id":id});
    let case = signed_in.procedure("moderation", &read, REVIEWER, StatusCode::OK).await;
    assert_eq!(case["reports"][0]["status"], "open");
}

/// Changing a block or cutting off public reads while the reader is checking
/// the session must withhold the pending response, not just future requests.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn history_rechecks_session_filters_and_world_after_a_lock_wait() {
    let (pool, _, mut indexer, reader) = history().await;
    indexer
        .ingest(&[post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction"))])
        .await
        .unwrap();
    let reply = request("reply", "reply");
    let mut wrong = reply.clone();
    wrong["actor"] = json!(BOB);
    reader.call(&wrong, READER, StatusCode::UNAUTHORIZED).await;
    reader.call(&reply, BOB, StatusCode::UNAUTHORIZED).await;
    let denied = reader.missing(&request("never", "reply")).await;
    let block = sqlx::query(
        "INSERT INTO service.moderation_safety \
         VALUES ($1, gen_random_uuid(), '{}', ARRAY[$2], '{}', 'warn', 'warn')",
    )
    .bind(READER)
    .bind(AUTHOR);
    let world_block = sqlx::query(
        "INSERT INTO service.moderation_safety \
         VALUES ($1, gen_random_uuid(), '{}', ARRAY[$2], '{}', 'warn', 'warn')",
    )
    .bind(WORLD)
    .bind(READER);
    let restrict = sqlx::query(
        "WITH changed AS (UPDATE service.public_read_epoch SET epoch = epoch + 1)
         INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1, '{}', true)",
    )
    .bind(WORLD);
    // A real conversion holds the epoch, not the signed-in reader's session.
    for (change, lock) in [
        (block, "SELECT pg_backend_pid() FROM service.oauth_sessions FOR UPDATE"),
        (
            world_block,
            "SELECT pg_backend_pid() FROM service.oauth_sessions FOR UPDATE",
        ),
        (
            restrict,
            "SELECT pg_backend_pid() FROM service.public_read_epoch FOR UPDATE",
        ),
    ] {
        assert_eq!(reader.read(&reply).await["post"]["cid"], "A");
        let mut tx = pool.begin().await.unwrap();
        let blocker = sqlx::query_scalar(lock).fetch_one(&mut *tx).await.unwrap();
        let (response, ()) = tokio::join!(reader.missing(&reply), async {
            wait_for_reader(&pool, blocker).await;
            change.execute(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
        });
        assert_eq!(response, denied);
        assert_eq!(reader.missing(&reply).await, denied);
        sqlx::query("DELETE FROM service.moderation_safety")
            .execute(&pool)
            .await
            .unwrap();
    }
}

/// Even an abandoned conversion can hold the release lock while the reader
/// signs out. An unchanged epoch alone must not release the old reply.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn signing_out_during_a_conversion_wait_withholds_the_reply() {
    let (pool, _, mut indexer, reader) = history().await;
    indexer
        .ingest(&[post_edit("p", 2, "B", post_value(WORLD, SCENE, "Correction"))])
        .await
        .unwrap();
    let reply = request("reply", "reply");
    assert_eq!(reader.read(&reply).await["post"]["cid"], "A");
    let mut tx = pool.begin().await.unwrap();
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid() FROM service.public_read_epoch FOR UPDATE")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let (response, ()) = tokio::join!(reader.call(&reply, READER, StatusCode::UNAUTHORIZED), async {
        wait_for_reader(&pool, blocker).await;
        sqlx::query("UPDATE service.oauth_sessions SET revoked = true")
            .execute(&pool)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
    });
    assert!(response.get("post").is_none());
}

/// The writer and the NPC owner are different people. Checking only the
/// writer or only the prose would leak a hidden name through Earlier versions.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn history_respects_the_npc_owner_and_filtered_name_without_attesting_author_claims() {
    let (pool, _, mut indexer, reader) = history().await;
    let mut correction = post_value(WORLD, SCENE, "Correction");
    correction["npc"] = json!({
        "grant":"3k5c5oqqa2225", "author":BOB, "controller":AUTHOR,
        "name":"Falcon", "card":"3k5c5oqqa2226", "cid":"bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454"
    });
    correction["rollPrompt"] = json!("3k5c5oqqa2227");
    indexer
        .ingest(&[
            post_edit("p", 2, "B", correction),
            decision("c", 6, "C", Some("B"), 1),
            post_edit("p", 3, "C", post_value(WORLD, SCENE, "Final")),
        ])
        .await
        .unwrap();
    let earlier = request("c", "earlier");
    let shown = reader.read(&earlier).await;
    assert_eq!(shown["post"]["value"]["body"], "Correction");
    assert!(shown["post"].get("npcName").is_none());
    assert!(shown["post"].get("answeredRoll").is_none());
    sqlx::query(
        "INSERT INTO service.moderation_safety VALUES ($1, gen_random_uuid(), '{}', '{}', '{falcon}', 'hide', 'warn')",
    )
    .bind(READER)
    .execute(&pool)
    .await
    .unwrap();
    reader.missing(&earlier).await;
    sqlx::query("DELETE FROM service.moderation_safety")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(reader.read(&earlier).await, shown);
    indexer.ingest(&[inactive(BOB)]).await.unwrap();
    reader.missing(&earlier).await;
}
