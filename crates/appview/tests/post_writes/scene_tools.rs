//! A host upgrade may be required for admission, but a second turn is not.

use std::sync::atomic::Ordering;

use atproto_record::tid::Tid;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{AUTHOR, Fixture, OWNER, SCENE, TenorProxy, WORLD, make_due, published_admission, token};

pub(super) const TOOLS: &str = "at.motet.pilot.play.sceneTools";
const MANAGE: &str = "at.motet.pilot.play.manageWorld";

pub(super) async fn forward(State(proxy): State<TenorProxy>, request: Request) -> Response {
    if request.uri().path().ends_with(TOOLS)
        && let Some(previous) = proxy.network.next_tool_check.lock().expect("tool check").take()
    {
        return axum::Json(previous).into_response();
    }
    proxy.router.oneshot(request).await.expect("tenor response")
}

async fn owner(fixture: &Fixture, method: &str, body: &Value) -> Value {
    let target = fixture.client.world_target(WORLD).await.expect("test World");
    let (bearer, _) = token(&fixture.network.key, OWNER, target.audience(), method);
    fixture
        .client
        .post(&target, &bearer, method, body)
        .await
        .expect("World response")
}

async fn answer(fixture: &Fixture) -> Value {
    let mut ask = json!({"actor":OWNER,"world":WORLD,"scene":SCENE,"membersOnly":false,"action":"status"});
    let status = owner(fixture, TOOLS, &ask).await;
    let roll = json!({"count":2,"sides":6,"modifier":1});
    let fields = ask.as_object_mut().expect("scene tools request");
    fields.insert(
        "sceneCid".into(),
        status.get("sceneCid").expect("current scene").clone(),
    );
    fields.insert(
        "revision".into(),
        status.get("revision").expect("current revision").clone(),
    );
    fields.insert("action".into(), json!("ask"));
    fields.insert("op".into(), json!(Tid::new().encode()));
    fields.insert("target".into(), json!(AUTHOR));
    fields.insert("roll".into(), roll.clone());
    let asked = owner(fixture, TOOLS, &ask).await;
    let prompt = asked.pointer("/prompts/0/prompt").expect("first prompt");
    let mut input = Fixture::post_input(&Tid::new().encode(), "I open the door.", WORLD, SCENE);
    let post = input.as_object_mut().expect("post request");
    post.insert("author".into(), json!(AUTHOR));
    post.insert("roll".into(), roll);
    post.insert("rollPrompt".into(), prompt.clone());
    input
}

async fn send(fixture: &Fixture, input: &Value) -> (StatusCode, Value) {
    let mut request = Fixture::create_request(&fixture.cookie, input);
    request
        .headers_mut()
        .insert("x-motet-account", AUTHOR.parse().expect("account DID"));
    fixture.request_json(request).await
}

/// A stale tab must not publish as the new active account, even when the
/// post has no mentions or images to trigger an account check.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn npc_and_prompt_posts_require_both_account_pins_before_publication() {
    let fixture = Fixture::new(false).await;
    let prompt = answer(&fixture).await;
    let mut borrowed = Fixture::post_input(&Tid::new().encode(), "Wait here.", WORLD, SCENE);
    let cid = atproto_dasl::compute_cid_from_json(&json!({"$type":"at.motet.pilot.character","name":"Keeper"}))
        .expect("character CID");
    borrowed["author"] = json!(AUTHOR);
    borrowed["npc"] = json!({
        "author": OWNER, "controller": AUTHOR, "card": Tid::new().encode(),
        "cid": cid.to_string(), "name": "Keeper", "grant": Tid::new().encode()
    });
    for mut post in [borrowed, prompt] {
        let (status, reply) = fixture.create_post(&post).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{reply}");
        post.as_object_mut().unwrap().remove("author");
        let (status, reply) = send(&fixture, &post).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{reply}");
    }
    assert_eq!(fixture.network.writes.load(Ordering::SeqCst), 0);
    assert!(fixture.network.submissions.lock().unwrap().is_empty());
}

/// The tenor spent the prompt, then its reply was lost. Requiring an open
/// World to ask for the receipt would strand this post in the outbox.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn archive_after_a_lost_reply_keeps_the_same_roll_and_place() {
    let fixture = Fixture::new(false).await;
    let network = &fixture.network;
    network.visible.store(true, Ordering::SeqCst);
    let input = answer(&fixture).await;
    network.lose_tenor_response.store(true, Ordering::SeqCst);
    let (status, pending) = send(&fixture, &input).await;
    assert_eq!(status, StatusCode::OK, "{pending}");
    assert_eq!(pending["status"], "pending");
    let first = published_admission(&fixture).await.record.unwrap();
    assert_eq!(first["rollPrompt"], input["rollPrompt"]);
    assert_eq!(first["roll"]["faces"].as_array().unwrap().len(), 2);
    let settings = owner(&fixture, MANAGE, &json!({"action":"get", "world":WORLD})).await;
    let archive = json!({"action":"archive", "world":WORLD, "op":"pause", "revision":settings["revision"]});
    assert_eq!(
        owner(&fixture, MANAGE, &archive).await["details"]["config"]["archived"],
        true
    );

    make_due(&fixture, input["op"].as_str().unwrap()).await;
    let (_, receipt) = send(&fixture, &input).await;
    assert_eq!(receipt["status"], "admitted", "{receipt}");
    assert_eq!(receipt["epoch"], first["place"]["epoch"]);
    assert_eq!(receipt["seq"], first["place"]["seq"]);
    assert_eq!(receipt["uri"], pending["uri"]);
    assert_eq!(receipt["cid"], pending["cid"]);
    assert_eq!(published_admission(&fixture).await.record.unwrap(), first);
    assert_eq!(network.writes.load(Ordering::SeqCst), 1);
    let submissions = network.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0]["op"], input["op"]);
    assert_eq!(submissions[0]["post"], first["post"]);
    assert_eq!(submissions[0], submissions[1]);
}

/// A replacement host might accept the post but ignore its prompt. Neither
/// earlier support nor a successful live prompt check can stand in for it.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_host_must_enforce_scene_tools_at_send_and_on_each_admission_attempt() {
    let fixture = Fixture::new(false).await;
    let network = &fixture.network;
    let input = answer(&fixture).await;
    let op = input["op"].as_str().unwrap();
    let controls = |value| *network.controls_override.lock().unwrap() = value;
    let unsupported = [
        json!({"setCast":true,"close":true,"exactPublicEdits":true}),
        json!({"setCast":true,"close":true,"sceneTools":false}),
    ];
    for value in &unsupported {
        controls(Some(value.clone()));
        let (status, reply) = send(&fixture, &input).await;
        assert_eq!(status, StatusCode::CONFLICT, "{reply}");
        assert_eq!(reply["error"], "Conflict");
    }
    assert_eq!(network.writes.load(Ordering::SeqCst), 0);
    controls(None);
    network.fail_tenor.store(true, Ordering::SeqCst);
    let (_, pending) = send(&fixture, &input).await;
    assert_eq!(pending["status"], "pending", "{pending}");
    network.fail_tenor.store(false, Ordering::SeqCst);
    network.visible.store(true, Ordering::SeqCst);
    for value in unsupported {
        controls(Some(value));
        make_due(&fixture, op).await;
        assert_eq!(send(&fixture, &input).await.1, pending);
        assert_eq!(network.submissions.lock().unwrap().len(), 1);
    }
    controls(None);
    make_due(&fixture, op).await;
    assert_eq!(send(&fixture, &input).await.1["status"], "admitted");
    assert_eq!(network.writes.load(Ordering::SeqCst), 1);
}

/// The original admission justifies the byline, not another write. A grant
/// revoked after enqueue must stop the edit before it overwrites the PDS.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn revoking_an_npc_before_dispatch_preserves_the_original_version() {
    use super::{edit_post, public_scene, replies::record};
    use motet_appview::{archive::Archive, event::Event, indexer::Indexer};
    use motet_rules::{Cid, RecordUri, StrongRef};
    use motet_tenor::admission::Fetched;
    use object_store::memory::InMemory;
    use std::sync::Arc;

    let fixture = Fixture::new(false).await;
    let network = &fixture.network;
    let time = "2026-12-01T00:00:00.000Z";
    let key = Tid::new().encode();
    let card = record(
        OWNER,
        &key,
        1,
        json!({"$type":"at.motet.pilot.character","name":"Keeper","createdAt":time}),
    );
    let listing = record(
        WORLD,
        &format!("{OWNER}.{key}"),
        1,
        json!({"$type":"at.motet.pilot.worldCharacter",
        "author":OWNER,"rkey":key,"createdAt":time}),
    );
    let npc = json!({"author":OWNER,"controller":AUTHOR,"card":key,"cid":card.cid,
        "name":"Keeper","grant":Tid::new().encode()});
    let scene = record(WORLD, SCENE, 2, public_scene("open", &[OWNER, AUTHOR]));
    let original = json!({"$type":"at.motet.pilot.post","world":WORLD,"scene":SCENE,"body":"The dore opens.",
        "register":"in-character","createdAt":time,"npc":npc});
    let post = record(AUTHOR, &Tid::new().encode(), 1, original.clone());
    let uri = post.uri();
    let pin = StrongRef::new(RecordUri::new(&uri), Cid::new(post.cid.as_deref().unwrap()));
    let fetched = Fetched::public_post(&pin, original.clone()).unwrap();
    network.records.lock().unwrap().insert(uri.clone(), fetched);
    network.values.lock().unwrap().insert(uri.clone(), original.clone());
    let admitted = record(
        WORLD,
        &Tid::new().encode(),
        3,
        json!({"$type":"at.motet.pilot.admission","scene":SCENE,
        "post":pin,"author":AUTHOR,"place":{"epoch":1,"seq":0},"npcGrant":npc["grant"]}),
    );
    let edit = json!({"world":WORLD,"scene":SCENE,"op":Tid::new().encode(),"actor":AUTHOR,
        "body":"The door opens.","post":pin,"previousAdmission":{"uri":admitted.uri(),"cid":admitted.cid}});
    // The projected version and the first check agree. The live tenor no
    // longer holds this assignment when the worker checks again.
    *network.next_tool_check.lock().unwrap() = Some(json!({"world":WORLD,"scene":SCENE,"actor":AUTHOR,
        "membersOnly":false,"sceneCid":scene.cid,"revision":Tid::new().encode(),
        "canAssign":false,"canAsk":false,"grants":[npc],"prompts":[]}));
    let archive = Archive::new(Arc::new(InMemory::new()), "npc-edits");
    let mut indexer = Indexer::start(fixture.pool.clone(), &archive).await.unwrap();
    indexer
        .ingest(&[card, listing, scene, post, admitted].map(Event::Record))
        .await
        .unwrap();
    let (status, reply) = edit_post(&fixture, &edit, AUTHOR).await;
    assert_eq!(status, StatusCode::CONFLICT, "{reply}");
    assert_eq!(reply["error"], "CharacterNotSent");
    assert_eq!(network.writes.load(Ordering::SeqCst), 0);
    assert_eq!(network.values.lock().unwrap()[&uri], original);
}
