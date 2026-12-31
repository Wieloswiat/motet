use atproto_dasl::compute_cid_from_json;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use object_store::memory::InMemory;

use super::*;
use crate::archive::Archive;
use crate::event::{Event, RecordEvent};
use crate::indexer::Indexer;
use crate::outbox::{self, DispatchPermission};

mod reservation;

const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const OWNER: &str = "did:web:owner.test";
const OP: &str = "3k5c5oqqa2222";
const NEXT: &str = "3k5c5oqqa2223";
const TIME: &str = "2026-12-20T12:00:00.000Z";

fn confirmed() -> Value {
    json!({"world":WORLD, "actor":OWNER, "action":"convert", "op":OP,
        "revision":URL_SAFE_NO_PAD.encode([1;32]), "acknowledge":true})
}

fn command(body: &Value) -> Result<ConvertWorldInput, XrpcError> {
    evidence::command(&Input {
        body: serde_json::to_vec(body).unwrap().into(),
        ..Input::default()
    })
}

/// A tab cannot manufacture an owner's acknowledgement by changing the action
/// on a status query or passing a receipt from another World.
#[test]
fn only_an_explicit_confirmation_can_start_a_conversion() {
    let mut body = confirmed();
    assert!(command(&body).is_ok());
    for (field, value) in [
        ("op", json!("stale")),
        ("acknowledge", json!(false)),
        ("action", json!("status")),
        ("action", json!("resume")),
        ("revision", Value::Null),
        ("revision", json!("new")),
        ("initial", json!({})),
        ("actor", json!(WORLD)),
        ("world", json!(OWNER)),
    ] {
        let mut bad = body.clone();
        bad[field] = value;
        assert!(command(&bad).is_err(), "{field}");
    }
    body.as_object_mut().unwrap().remove("acknowledge");
    assert!(command(&body).is_err());
    body.as_object_mut().unwrap().remove("revision");
    body["action"] = json!("resume");
    assert!(command(&body).is_ok());
    body["action"] = json!("status");
    assert!(command(&body).is_err());
}

fn cid(value: &Value) -> String {
    compute_cid_from_json(value).unwrap().to_string()
}

fn frozen(pins: &Value) -> Value {
    json!({"actor":OWNER, "world":WORLD, "phase":"frozen", "op":OP, "publicationBefore":1,
        "initial":{"cid":cid(&json!({"head":1})), "data":cid(&json!({"tree":1})), "rev":OP},
        "finalCid":cid(&json!({"head":2})), "records":pins})
}

/// Treat each pin as a unique World record. Deduplicating by URI or trusting
/// the host's collection name could silently lose a decision.
#[test]
fn a_frozen_receipt_cannot_mix_phases_accounts_or_record_owners() {
    let form = command(&confirmed()).unwrap();
    let pin = json!({"uri":format!("at://{WORLD}/at.motet.pilot.scene/room"), "cid":cid(&scene())});
    let valid = frozen(&json!([pin]));
    assert!(evidence::checked(valid.clone(), &form).is_ok());
    for (field, value) in [
        ("actor", json!(WORLD)),
        ("world", json!(OWNER)),
        ("op", json!("other")),
        ("phase", json!("closing")),
        ("phase", json!("membersOnly")),
        ("revision", confirmed()["revision"].clone()),
        ("publicationBefore", json!(-1)),
        ("finalCid", Value::Null),
        ("initial", json!({})),
        ("records", json!([pin, pin])),
        (
            "records",
            json!([{"uri":"at://did:web:other.test/at.motet.pilot.scene/room", "cid":pin["cid"]}]),
        ),
        (
            "records",
            json!([{"uri":format!("at://{WORLD}/at.motet.pilot.post/{OP}"), "cid":pin["cid"]}]),
        ),
        ("records", json!([{"uri":pin["uri"], "cid":"invalid"}])),
        ("body", json!("extra")),
    ] {
        let mut bad = valid.clone();
        bad[field] = value;
        assert!(evidence::checked(bad, &form).is_err(), "{field}");
    }
}

fn record(did: &str, key: &str, rev: &str, body: Value) -> RecordEvent {
    RecordEvent {
        did: did.into(),
        collection: body["$type"].as_str().unwrap().into(),
        rkey: key.into(),
        rev: rev.into(),
        action: crate::event::Action::Create,
        cid: Some(cid(&body)),
        record: Some(body),
    }
}

fn scene() -> Value {
    json!({"$type":"at.motet.pilot.scene", "title":"Harbour", "state":"open", "createdAt":TIME,
        "cast":[OWNER], "openedBy":OWNER})
}

async fn setup() -> (PgPool, Archive, Indexer) {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    indexer
        .ingest(&[Event::Record(record(WORLD, "room", OP, scene()))])
        .await
        .unwrap();
    (pool, archive, indexer)
}

async fn status(pool: &PgPool, value: Value) -> Progress {
    let form = command(&json!({"actor":OWNER, "world":WORLD, "action":"status"})).unwrap();
    let checked = evidence::checked(value, &form).unwrap();
    let gate = Gate::read(pool, WORLD).await.unwrap();
    gate.check(&form, &checked).unwrap();
    gate.status(pool, checked).await.unwrap()
}

async fn reads_restricted(pool: &PgPool) -> bool {
    sqlx::query_scalar("SELECT reads_restricted FROM service.public_post_cutoff WHERE world = $1")
        .bind(WORLD)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// If the start reply is lost, even a worker that claimed the job before
/// the outage must not publish. Only the exact operation can resume.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn lost_start_stops_dispatch_and_status_never_restarts_it() {
    let (pool, _, _) = setup().await;
    let form = command(&confirmed()).unwrap();
    let revision = form.revision.as_deref().unwrap();
    let public = json!({"actor":OWNER,"world":WORLD,"phase":"public","revision":revision});
    assert!(matches!(status(&pool, public.clone()).await, Progress::Public(_)));
    let payload = json!({"world":WORLD,"stage":"publish"});
    let id = outbox::enqueue(&pool, OWNER, "post", outbox::POST_KIND, &payload)
        .await
        .unwrap();
    let job = outbox::claim_post(&pool, "worker", Some(id)).await.unwrap().unwrap();
    let mark = || outbox::mark_publishing(&pool, &job, "worker", WORLD, "https://pds.example.test");
    assert!(matches!(mark().await.unwrap(), DispatchPermission::Open(())));
    let browser = reservation::Browser::new(&pool).await;
    let before = Gate::read(&pool, WORLD).await.unwrap();
    browser.reserve(&before, &form, revision).await.unwrap();
    assert!(!reads_restricted(&pool).await);
    assert!(matches!(mark().await.unwrap(), DispatchPermission::Closed));
    assert!(matches!(
        outbox::dispatch_permission(&pool, &job, "worker", WORLD, "publishing", 0)
            .await
            .unwrap(),
        DispatchPermission::Closed
    ));
    assert!(matches!(status(&pool, public).await, Progress::Started("closing", op) if op == OP));
    let pending = Gate::read(&pool, WORLD).await.unwrap();
    assert!(pending.started.is_none());
    assert!(!reads_restricted(&pool).await);
    let mut other = form.clone();
    other.op = Some(NEXT.into());
    assert!(browser.reserve(&before, &other, revision).await.is_err());
    assert!(browser.reserve(&pending, &other, revision).await.is_err());
    let resume = command(&json!({"actor":OWNER, "world":WORLD, "action":"resume", "op":OP})).unwrap();
    browser.reserve(&pending, &resume, revision).await.unwrap();
    let newer = URL_SAFE_NO_PAD.encode([2; 32]);
    assert!(browser.reserve(&pending, &resume, &newer).await.is_err());
    other.revision = Some(newer.clone());
    browser.reserve(&pending, &other, &newer).await.unwrap();
    assert!(browser.reserve(&pending, &resume, revision).await.is_err());
    drop(browser);
    assert!(cutoff::is_closed(&pool, WORLD).await.unwrap());
}

/// An invitation can arrive after eligibility was checked. Blocking cleanup
/// alongside posts would strand the conversion. After start even a delayed
/// cancellation must not reach a frozen roster.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn pending_start_allows_public_cleanup_until_the_same_conversion_starts() {
    use super::super::membership::check_public;

    let (pool, _, _) = setup().await;
    let form = command(&confirmed()).unwrap();
    let revision = form.revision.as_deref().unwrap();
    let browser = reservation::Browser::new(&pool).await;
    let gate = Gate::read(&pool, WORLD).await.unwrap();
    browser.reserve(&gate, &form, revision).await.unwrap();
    let cancel = serde_json::from_value(json!({"world":WORLD,"action":"cancel","membersOnly":false,
        "member":"did:web:late.test","revision":NEXT,"op":"cancel"}))
    .unwrap();
    check_public(&pool, &cancel).await.unwrap();
    assert!(cutoff::is_closed(&pool, WORLD).await.unwrap());

    let resume = command(&json!({"actor":OWNER, "world":WORLD, "action":"resume", "op":OP})).unwrap();
    let pending = Gate::read(&pool, WORLD).await.unwrap();
    browser.reserve(&pending, &resume, revision).await.unwrap();
    drop(browser);
    let room = record(WORLD, "room", OP, scene());
    let reply = frozen(&json!([pin(&room)]));
    let Status::Started(receipt, Phase::Frozen { head, records }) = evidence::checked(reply, &resume).unwrap() else {
        panic!("expected a frozen receipt")
    };
    assert_eq!(cutoff::close(&pool, &receipt).await.unwrap(), CloseResult::Closed);
    assert!(!reads_restricted(&pool).await);
    assert!(check_public(&pool, &cancel).await.is_err());
    assert!(history::restrict(&pool, &receipt, &head, &records).await.unwrap());
}

fn pin(event: &RecordEvent) -> Value {
    json!({"uri":event.uri(), "cid":event.cid})
}

/// An omitted decision or a late post cannot count as checked history. A
/// successful finish without its acknowledgement must leave reads restricted
/// but not report completion. A replay must not accept changed bytes or revs.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn confirmation_needs_exact_history_even_after_restart_and_rebuild() {
    let (pool, archive, mut indexer) = setup().await;
    let form = command(&confirmed()).unwrap();
    let room = record(WORLD, "room", OP, scene());
    let post = record(
        OWNER,
        OP,
        OP,
        json!({"$type":"at.motet.pilot.post", "world":WORLD,"scene":"room",
        "register":"out-of-character", "body":"The boat has landed.","createdAt":TIME}),
    );
    let admission = record(
        WORLD,
        NEXT,
        NEXT,
        json!({"$type":"at.motet.pilot.admission", "author":OWNER,
        "scene":"room", "place":{"epoch":0,"seq":1}, "post":pin(&post), "authorityRev":1, "createdAt":TIME}),
    );
    let mut reply = frozen(&json!([pin(&room), pin(&admission)]));
    let Status::Started(receipt, Phase::Frozen { head, records }) = evidence::checked(reply.clone(), &form).unwrap()
    else {
        panic!("expected a frozen receipt")
    };
    assert!(matches!(
        status(&pool, reply.clone()).await,
        Progress::Started("checking", _)
    ));
    assert!(!cutoff::is_closed(&pool, WORLD).await.unwrap());
    assert_eq!(cutoff::close(&pool, &receipt).await.unwrap(), CloseResult::Closed);
    assert!(!history::restrict(&pool, &receipt, &head, &records).await.unwrap());
    indexer.ingest(&[Event::Record(admission)]).await.unwrap();
    assert!(
        !history::ready(&pool, WORLD)
            .await
            .expect("preflight before the author event")
    );
    assert!(!history::restrict(&pool, &receipt, &head, &records).await.unwrap());
    let partial = Archive::new(Arc::new(InMemory::new()), "before-player-post");
    let mut backup = partial.writer().await.expect("open partial archive");
    for (_, events) in archive.read_from(0).await.expect("read World records") {
        backup.append(&events).await.expect("copy World records");
    }
    drop(backup);
    indexer.ingest(&[Event::Record(post)]).await.unwrap();
    assert!(
        history::ready(&pool, WORLD)
            .await
            .expect("preflight after the author event")
    );
    let omitted = json!({room.uri(): room.cid});
    assert!(!history::restrict(&pool, &receipt, &head, &omitted).await.unwrap());
    assert!(!reads_restricted(&pool).await);
    assert!(history::restrict(&pool, &receipt, &head, &records).await.unwrap());
    assert!(reads_restricted(&pool).await);
    drop(indexer);
    crate::projection::rebuild(&pool, &partial)
        .await
        .expect("partial restore");
    assert!(
        history::completion(&pool, &receipt, &head)
            .await
            .expect("check author")
            .is_none()
    );
    assert!(
        !history::confirm(&pool, &receipt, &head)
            .await
            .expect("finish without author")
    );
    assert!(reads_restricted(&pool).await);
    crate::projection::rebuild(&pool, &archive).await.unwrap();
    reply["phase"] = json!("membersOnly");
    reply.as_object_mut().unwrap().remove("records");
    assert!(matches!(
        status(&pool, reply.clone()).await,
        Progress::Started("checking", _)
    ));
    assert_eq!(history::completion(&pool, &receipt, &head).await.unwrap(), Some(false));
    assert!(!history::confirm(&pool, &receipt, "wrong").await.unwrap());
    assert!(reads_restricted(&pool).await);
    assert!(history::confirm(&pool, &receipt, &head).await.unwrap());
    assert!(matches!(
        status(&pool, reply.clone()).await,
        Progress::Started("membersOnly", _)
    ));
    let mut restarted = Indexer::start(pool.clone(), &archive).await.unwrap();
    restarted
        .ingest(&[Event::Record(record(WORLD, "room", NEXT, scene()))])
        .await
        .unwrap();
    assert!(matches!(status(&pool, reply).await, Progress::Started("checking", _)));
    assert!(reads_restricted(&pool).await);
    assert!(!history::restrict(&pool, &receipt, &head, &records).await.unwrap());
}

/// Equality of CIDs says nothing about whether a signed scene is readable.
/// A malformed record or a closing with no decision must stop before finish.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn matching_bytes_cannot_excuse_an_invalid_scene_or_closing() {
    let (pool, _, mut indexer) = setup().await;
    let mut bad = scene();
    bad["state"] = json!("unsupported");
    let room = record(WORLD, "room", NEXT, bad);
    let form = command(&confirmed()).unwrap();
    let Status::Started(receipt, Phase::Frozen { head, records }) =
        evidence::checked(frozen(&json!([pin(&room)])), &form).unwrap()
    else {
        panic!("expected a frozen receipt")
    };
    assert_eq!(cutoff::close(&pool, &receipt).await.unwrap(), CloseResult::Closed);
    indexer.ingest(&[Event::Record(room)]).await.unwrap();
    assert!(!history::restrict(&pool, &receipt, &head, &records).await.unwrap());

    let valid_room = record(WORLD, "room", "3k5c5oqqa2224", scene());
    let closing = record(
        WORLD,
        NEXT,
        "3k5c5oqqa2225",
        json!({"$type":"at.motet.pilot.closing", "createdAt":TIME,
        "admission":{"uri":format!("at://{WORLD}/at.motet.pilot.admission/{OP}"),"cid":head},
        "post":{"uri":format!("at://{OWNER}/at.motet.pilot.post/{OP}"),"cid":head},
        "scene":"room", "place":{"epoch":1,"seq":1}}),
    );
    let pins = json!({valid_room.uri():valid_room.cid,closing.uri():closing.cid});
    indexer
        .ingest(&[Event::Record(valid_room), Event::Record(closing)])
        .await
        .unwrap();
    assert!(!history::restrict(&pool, &receipt, &head, &pins).await.unwrap());
    assert_eq!(history::completion(&pool, &receipt, &head).await.unwrap(), None);
}
