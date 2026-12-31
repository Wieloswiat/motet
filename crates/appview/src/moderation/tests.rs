use atproto_dasl::compute_cid_from_json;
use axum::body::to_bytes;
use axum::http::{HeaderValue, header};
use axum::response::Response;
use object_store::memory::InMemory;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

const REPORTER: &str = "did:plc:abcdefghijklmnopqrstuvwx";
const SUBJECT: &str = "did:plc:abcdefghijklmnopqrstuvwy";
const OPERATOR: &str = "did:plc:abcdefghijklmnopqrstuvwz";
const OTHER: &str = "did:plc:abcdefghijklmnopqrstuvw2";
const SECRET: &str = "confidential allegation";

fn session(actor: &str) -> Caller {
    Caller::AppviewSession {
        did: actor.into(),
        handle: "person.example".into(),
    }
}

fn request(actor: &str, body: &Value) -> Input {
    let mut input = Input {
        body: serde_json::to_vec(body).unwrap().into(),
        ..Input::default()
    };
    input
        .headers
        .insert("x-motet-account", HeaderValue::from_str(actor).unwrap());
    input
}

fn complaint() -> Value {
    json!({"actor":REPORTER, "action":"report", "recipient":"motet", "subject":SUBJECT,
           "op":Uuid::new_v4(), "reason":"harassment", "note":SECRET})
}

async fn setup() -> (PgPool, Indexer) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    (pool, indexer)
}

async fn json_body(response: Response) -> Value {
    assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn report(pool: &PgPool, moderators: &Moderators, body: &Value) -> Result<Value, XrpcError> {
    let actor = body["actor"].as_str().unwrap();
    let mut tx = pool.begin().await.unwrap();
    let result = reports::handle(&mut tx, moderators, actor, &request(actor, body)).await?;
    tx.commit().await.unwrap();
    Ok(json_body(result).await)
}

/// The registry also accepts service tokens. A bearer, a missing pin or a
/// stale page must not read another account's filters or review its queue.
#[test]
fn only_the_pinned_browser_account_can_moderate_or_change_filters() {
    let moderators = Moderators::new(OPERATOR).unwrap();
    let service = Caller::Service {
        did: OPERATOR.into(),
        lxm: REPORTS.nsid.into(),
        audience: "did:web:motet.test".into(),
        jti: None,
        expires_at: u64::MAX,
    };
    for action in ["list", "get"] {
        let mut input = request(OPERATOR, &json!({"action":action,"actor":OPERATOR}));
        for caller in [Caller::Anonymous, service.clone(), session(OTHER)] {
            assert_eq!(account(&caller, &input), Err(XrpcError::AuthRequired));
        }
        input
            .headers
            .append("x-motet-account", HeaderValue::from_static(OPERATOR));
        assert_eq!(account(&session(OPERATOR), &input), Err(XrpcError::AuthRequired));
        input.headers.clear();
        assert_eq!(account(&session(OPERATOR), &input), Err(XrpcError::AuthRequired));
        input.headers.insert("x-motet-account", HeaderValue::from_static(OTHER));
        let stale = match action {
            "list" => reports::parse(&moderators, OTHER, &input).map(|_| ()),
            _ => safety::parse(OTHER, &input).map(|_| ()),
        };
        drop(input);
        assert_eq!(stale.unwrap_err(), forbidden());
    }
    assert!(Moderators::new("alice.example").is_err());
    assert!(Moderators::new(&format!("{OPERATOR},did:web:motet.test")).is_err());
    for action in ["list", "read", "dismiss", "resolve"] {
        let mut body = json!({"action":action,"actor":OTHER});
        if action != "list" {
            body["id"] = json!(Uuid::new_v4());
        }
        assert_eq!(
            reports::parse(&moderators, OTHER, &request(OTHER, &body)).unwrap_err(),
            forbidden()
        );
    }
}

/// An old or malicious form must not silently reroute a report, downgrade a
/// malformed post to an account, or echo the note in a validation error.
#[test]
fn recipient_reason_and_exact_subject_are_not_optional_hints() {
    let moderators = Moderators::new(OPERATOR).unwrap();
    for (field, value) in [
        ("recipient", json!("world")),
        ("world", json!(OTHER)),
        ("subject", json!(REPORTER)),
        ("subject", json!("person.example")),
        ("subject", json!("did:plc:wrong")),
        ("reason", json!("rules")),
        ("reason", Value::Null),
        ("reason", json!(SECRET)),
        ("op", json!(SECRET)),
        ("uri", json!("at:space/private")),
        ("cid", json!(SECRET)),
        ("note", json!("x".repeat(2001))),
        ("note", json!("\0")),
        ("status", json!("resolved")),
        ("id", json!(Uuid::new_v4())),
    ] {
        let mut body = complaint();
        body[field] = value;
        let result = reports::parse(&moderators, REPORTER, &request(REPORTER, &body))
            .and_then(|(form, _)| reports::filing(&form).map(|_| ()));
        assert_eq!(result, Err(invalid()));
    }
}

/// A unique operation without payload comparison can accept a changed target.
/// A queue-only conflict check leaks the note through a guessed detail id.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn one_receipt_excludes_both_parties_from_review_and_closes_once() {
    let (pool, _indexer) = setup().await;
    let moderators = Moderators::new(&format!("{REPORTER},{SUBJECT},{OPERATOR},{OTHER}")).unwrap();
    let body = complaint();
    for allow in [String::new(), format!("{REPORTER},{SUBJECT}")] {
        let error = report(&pool, &Moderators::new(&allow).unwrap(), &body)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            XrpcError::Protocol {
                name: "Unavailable",
                ..
            }
        ));
    }
    let send = || report(&pool, &moderators, &body);
    let (first, retry) = tokio::join!(send(), send());
    let receipt = first.unwrap();
    assert_eq!(receipt, retry.unwrap());
    assert!(!receipt.to_string().contains(SECRET));
    let id = &receipt["reports"][0]["id"];
    for (field, value) in [
        ("subject", json!(OTHER)),
        ("reason", json!("danger")),
        ("note", json!("changed")),
    ] {
        let mut changed = body.clone();
        changed[field] = value;
        assert_eq!(report(&pool, &moderators, &changed).await.unwrap_err(), conflict());
    }
    for actor in [REPORTER, SUBJECT] {
        let list = report(&pool, &moderators, &json!({"action":"list","actor":actor}))
            .await
            .unwrap();
        assert_eq!(list["reports"], json!([]));
        assert!(list.get("cursor").is_none());
        for action in ["read", "resolve", "dismiss"] {
            let command = json!({"action":action,"actor":actor,"id":id});
            assert_eq!(
                report(&pool, &moderators, &command).await.unwrap_err(),
                XrpcError::NotFound
            );
        }
    }
    let case = json!({"action":"read","actor":OPERATOR,"id":id});
    let detail = report(&pool, &moderators, &case).await.unwrap();
    assert_eq!(detail["reports"][0]["reporter"], REPORTER);
    assert_eq!(detail["reports"][0]["note"], SECRET);
    let resolve = json!({"action":"resolve","actor":OPERATOR,"id":id});
    let dismiss = json!({"action":"dismiss","actor":OTHER,"id":id});
    let (left, right) = tokio::join!(
        report(&pool, &moderators, &resolve),
        report(&pool, &moderators, &dismiss)
    );
    let (closed, replay, expected) = match (left, right) {
        (Ok(v), Err(e)) if e == conflict() => (v, &resolve, "resolved"),
        (Err(e), Ok(v)) if e == conflict() => (v, &dismiss, "dismissed"),
        _ => panic!("one decision must win"),
    };
    assert_eq!(closed["reports"][0]["status"], expected);
    assert_eq!(closed, report(&pool, &moderators, replay).await.unwrap());
    let history = json!({"actor":REPORTER,"action":"history"});
    let mine = report(&pool, &moderators, &history).await.unwrap();
    assert_eq!(mine["reports"], closed["reports"]);
    assert_eq!(mine["reports"], send().await.unwrap()["reports"]);
    assert!(mine["reports"][0].get("reporter").is_none());
    assert!(!mine.to_string().contains(SECRET));
}

/// Withholding a case after LIMIT can still leak its presence in a cursor,
/// and returning full rows leaks reports to a cached case list.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn queue_paging_never_counts_accusations_against_the_current_reviewer() {
    let (pool, _indexer) = setup().await;
    let moderators = Moderators::new(&format!("{OPERATOR},{OTHER}")).unwrap();
    let list = json!({"actor":OPERATOR,"action":"list","status":"open"});
    let mut hidden = complaint();
    hidden["subject"] = json!(OPERATOR);
    report(&pool, &moderators, &hidden).await.unwrap();
    for _ in 0..25 {
        report(&pool, &moderators, &complaint()).await.unwrap();
    }
    let full = report(&pool, &moderators, &list).await.unwrap();
    assert!(full.get("cursor").is_none());
    assert!(!full.to_string().contains(SECRET));
    assert!(!full.to_string().contains(REPORTER));
    assert_eq!(full["reports"].as_array().unwrap().len(), 25);
    report(&pool, &moderators, &complaint()).await.unwrap();
    let first = report(&pool, &moderators, &list).await.unwrap();
    let mut next = list;
    next["cursor"] = first["cursor"].clone();
    let final_page = report(&pool, &moderators, &next).await.unwrap();
    assert_eq!(final_page["reports"].as_array().unwrap().len(), 1);
    let remaining = &final_page["reports"][0];
    assert_eq!(remaining["subject"], SUBJECT);
    assert!(!first["reports"].as_array().unwrap().contains(remaining));
    assert!(final_page.get("cursor").is_none());
}

fn record(did: &str, collection: &str, key: &str, value: &Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        collection: collection.into(),
        rkey: key.into(),
        rev: "3l22222222222".into(),
        action: Action::Create,
        cid: Some(compute_cid_from_json(value).unwrap().to_string()),
        record: Some(value.clone()),
    })
}

/// Valid personal records are not necessarily public scene posts. Checking
/// just the current URI could expose a restricted pin after an edit. Losing
/// that pin must not lose the case or give another reporter its operation ID.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_post_report_needs_the_exact_public_admission_only_once() {
    let (pool, mut indexer) = setup().await;
    let moderators = Moderators::new(OPERATOR).unwrap();
    let post = json!({"world":OTHER,"scene":"room","body":"public prose"});
    let uri = format!("at://{SUBJECT}/at.motet.pilot.post/3l22222222222");
    let cid = compute_cid_from_json(&post).unwrap().to_string();
    let mut request = complaint();
    request["uri"] = json!(uri);
    request["cid"] = json!(cid);
    request["reason"] = json!("rules");
    indexer
        .ingest(&[
            record(OTHER, "at.motet.pilot.scene", "room", &json!({"state":"open"})),
            record(SUBJECT, "at.motet.pilot.post", "3l22222222222", &post),
        ])
        .await
        .unwrap();
    assert_eq!(
        report(&pool, &moderators, &request).await.unwrap_err(),
        XrpcError::NotFound
    );
    let admission = json!({"author":SUBJECT,"scene":"room","place":{"epoch":1,"seq":1},"post":{"uri":uri,"cid":cid}});
    indexer
        .ingest(&[record(OTHER, "at.motet.pilot.admission", "pin", &admission)])
        .await
        .unwrap();
    let mut wrong = request.clone();
    wrong["subject"] = json!(OTHER);
    assert_eq!(report(&pool, &moderators, &wrong).await.unwrap_err(), invalid());
    wrong["subject"] = json!(SUBJECT);
    wrong["cid"] = json!(compute_cid_from_json(&admission).unwrap().to_string());
    assert_eq!(
        report(&pool, &moderators, &wrong).await.unwrap_err(),
        XrpcError::NotFound
    );
    let receipt = report(&pool, &moderators, &request).await.unwrap();
    assert_eq!(receipt["reports"][0]["cid"], cid);
    assert!(!receipt.to_string().contains("public prose"));
    let mut moved = record(
        SUBJECT,
        "at.motet.pilot.post",
        "3l22222222222",
        &json!({"world":OPERATOR}),
    );
    if let Event::Record(r) = &mut moved {
        r.rev = "3l22222222223".into();
        r.action = Action::Update;
    }
    indexer.ingest(&[moved]).await.unwrap();
    assert_eq!(report(&pool, &moderators, &request).await.unwrap(), receipt);
    sqlx::query("INSERT INTO service.public_post_cutoff (world, started, reads_restricted) VALUES ($1,'{}',true)")
        .bind(OTHER)
        .execute(&pool)
        .await
        .unwrap();
    let id = &receipt["reports"][0]["id"];
    let retry = report(&pool, &moderators, &request).await.unwrap();
    assert_eq!(retry["op"], request["op"]);
    assert_eq!(&retry["reports"][0]["id"], id);
    assert!(retry["reports"][0].get("uri").is_none());
    assert!(retry["reports"][0].get("cid").is_none());
    for query in [
        json!({"actor":REPORTER,"action":"history"}),
        json!({"actor":OPERATOR,"action":"list"}),
        json!({"actor":OPERATOR,"action":"read","id":id}),
        json!({"actor":OPERATOR,"action":"resolve","id":id}),
    ] {
        let response = report(&pool, &moderators, &query).await.unwrap();
        let case = &response["reports"][0];
        assert_eq!(&case["id"], id);
        assert!(response.get("op").is_none());
        assert!(case.get("uri").is_none() && case.get("cid").is_none());
        if query["action"] == "read" {
            assert_eq!(case["note"], SECRET);
        }
    }
    request["op"] = json!(Uuid::new_v4());
    assert_eq!(
        report(&pool, &moderators, &request).await.unwrap_err(),
        XrpcError::NotFound
    );
}

async fn safety_request(pool: &PgPool, body: &Value) -> Result<Value, XrpcError> {
    let actor = body["actor"].as_str().unwrap();
    let mut tx = pool.begin().await.unwrap();
    let result = safety::handle(&mut tx, actor, &request(actor, body)).await?;
    tx.commit().await.unwrap();
    Ok(json_body(result).await)
}

/// A stale settings form must not silently unblock someone. A partial write
/// of invalid label choices must not erase a person's muted words.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn safety_choices_survive_invalid_edits_and_racing_account_changes() {
    let (pool, _indexer) = setup().await;
    let read = json!({"actor":REPORTER,"action":"get"});
    let start = safety_request(&pool, &read).await.unwrap();
    let mut block = json!({"actor":REPORTER,"action":"block","subject":SUBJECT,"revision":start["revision"]});
    let race = || safety_request(&pool, &block);
    let blocked = match tokio::join!(race(), race()) {
        (Ok(v), Err(e)) | (Err(e), Ok(v)) if e == conflict() => v,
        _ => panic!("a revision authorizes only one write"),
    };
    let mut save = json!({"actor":REPORTER,"action":"save","words":["spiders"],"content":"show","spoilers":"hide",
        "revision":blocked["revision"]});
    let saved = safety_request(&pool, &save).await.unwrap();
    assert_eq!(saved["blocked"], json!([SUBJECT]));
    assert_eq!(saved["words"], json!(["spiders"]));
    save["revision"] = saved["revision"].clone();
    save["words"] = json!(["changed"]);
    save["spoilers"] = json!("show");
    assert_eq!(safety_request(&pool, &save).await.unwrap_err(), invalid());
    save["spoilers"] = json!("warn");
    save["words"] = json!(["spiders", "Spiders"]);
    assert_eq!(safety_request(&pool, &save).await.unwrap_err(), invalid());
    assert_eq!(safety_request(&pool, &read).await.unwrap(), saved);
    block["action"] = json!("unblock");
    assert_eq!(safety_request(&pool, &block).await.unwrap_err(), conflict());
    let mut current = saved;
    for action in ["mute", "unblock", "unmute"] {
        block["action"] = json!(action);
        block["revision"] = current["revision"].clone();
        current = safety_request(&pool, &block).await.unwrap();
        if action == "unblock" {
            assert_eq!(current["muted"], json!([SUBJECT]));
            assert_eq!(current["blocked"], json!([]));
        }
    }
    assert_eq!(current["muted"], json!([]));
    let theirs = json!({"actor":SUBJECT,"action":"get"});
    assert_eq!(safety_request(&pool, &theirs).await.unwrap(), start);
}
