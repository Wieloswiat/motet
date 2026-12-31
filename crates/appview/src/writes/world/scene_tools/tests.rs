use atproto_dasl::compute_cid_from_json;
use atproto_identity::traits::IdentityResolver;
use axum::http::{HeaderMap, header};
use chrono::Utc;
use motet_net::{Fetcher, Policy, identity::DidResolver};
use object_store::memory::InMemory;
use serde_json::json;

use super::*;
use crate::archive::Archive;
use crate::event::{Action, Event, RecordEvent};
use crate::indexer::Indexer;

const WORLD: &str = "did:web:world.test";
const OWNER: &str = "did:web:owner.test";
const PLAYER: &str = "did:web:player.test";
const CARD: &str = "3jzfcijpj2z2a";
const GRANT: &str = "3jzfcijpj2z2b";
const REV: &str = "3jzfcijpj2z2c";

fn cid(value: &Value) -> String {
    compute_cid_from_json(value).unwrap().to_string()
}

fn controls() -> Value {
    json!({
        "actor":PLAYER,"world":WORLD,"scene":"gate","membersOnly":true,
        "revision":REV,"sceneCid":cid(&json!({"gate":true})),"canAsk":false,"canAssign":false,
        "grants":[{"controller":PLAYER,"author":OWNER,"card":CARD,"name":"Café","grant":GRANT,"revision":REV}],
        "prompts":[]
    })
}

/// The host cannot substitute its own choice or return another reader's
/// controls. Even a manager of rolls cannot see other players' NPCs.
#[test]
fn private_controls_only_return_the_requested_choice_and_authorized_players() {
    let id = uuid::Uuid::new_v4().to_string();
    let request = status(WORLD, "gate", PLAYER, true);
    let present = |value| browser_reply(Some(id.clone()), checked(&request, value)?);
    let mut reply = controls();
    let page = serde_json::to_value(present(reply.clone()).unwrap()).unwrap();
    assert_eq!(page["id"], id);
    assert_eq!(page["grants"], reply["grants"]);
    for key in ["world", "scene", "membersOnly"] {
        assert!(page.get(key).is_none());
    }
    for (field, value) in [
        ("actor", json!(OWNER)),
        ("world", json!(OWNER)),
        ("scene", json!("garden")),
        ("membersOnly", json!(false)),
        ("id", json!(id)),
        ("cards", json!([])),
    ] {
        let mut other = reply.clone();
        other[field] = value;
        assert_eq!(present(other), Err(upstream()));
    }
    reply["canAsk"] = json!(true);
    reply["players"] = json!([PLAYER, OWNER]);
    assert!(present(reply.clone()).is_ok());
    reply["grants"][0]["controller"] = json!(OWNER);
    assert_eq!(present(reply), Err(upstream()));
}

/// Reusing a real grant ID must not permit forgery of the name or card
/// version. The permission check itself must not disclose draft prose or
/// turn an unrelated roll into an answer, including on an edit.
#[test]
fn the_world_checks_only_the_choices_and_the_writer_requires_the_exact_pin() {
    let response = controls();
    let mut draft = json!({
        "world": WORLD, "scene":"gate", "body":"Still drafting", "register":"in-character",
        "roll":{"count":2,"sides":6,"modifier":0},"npc":response["grants"][0]
    });
    let request = post_request(&draft, PLAYER, true).unwrap();
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({
            "world":WORLD,"scene":"gate","actor":PLAYER,"membersOnly":true,"action":"check","grant":GRANT
        })
    );
    let reply = checked(&request, response).unwrap();
    require_exact_npc(&reply, &draft).unwrap();
    for (field, value) in [("name", "Other"), ("controller", OWNER), ("revision", GRANT)] {
        let mut amended = draft.clone();
        amended["npc"][field] = json!(value);
        assert_eq!(require_exact_npc(&reply, &amended), Err(conflict()));
    }
    draft["rollPrompt"] = json!(REV);
    let request = post_request(&draft, PLAYER, true).unwrap();
    assert!(!reply.matches(&request));
    draft.as_object_mut().unwrap().remove("roll");
    assert!(post_request(&draft, PLAYER, true).is_err());
    draft["previousAdmission"] =
        json!({"uri":"at://did:web:world.test/at.motet.pilot.admission/gate", "cid":cid(&draft)});
    let correction = post_request(&draft, PLAYER, false).expect("NPC edit after answering");
    assert_eq!(correction.action, "check");
    assert_eq!(correction.grant.as_deref(), Some(GRANT));
    assert!(correction.prompt.is_none() && correction.roll.is_none());
    let mut revoked = reply;
    revoked.grants.clear();
    assert!(!revoked.matches(&correction));
    assert_eq!(require_exact_npc(&revoked, &draft), Err(conflict()));

    draft.as_object_mut().expect("post").remove("npc");
    assert_eq!(
        post_request(&draft, PLAYER, false).expect("ordinary edit after answering"),
        status(WORLD, "gate", PLAYER, false)
    );
}

fn record(did: &str, key: &str, value: Value) -> Event {
    Event::Record(RecordEvent {
        did: did.into(),
        collection: value["$type"].as_str().unwrap().into(),
        rkey: key.into(),
        rev: REV.into(),
        action: Action::Create,
        cid: Some(cid(&value)),
        record: Some(value),
    })
}

async fn available(pool: &PgPool, request: &SceneToolsInput, reply: &SceneToolsOutput) -> bool {
    let mut page = reply.clone();
    filter_public(pool, request, &mut page).await.unwrap();
    !page.grants.is_empty()
}

/// A host's assignment is not enough. An unchanged card key must not restore
/// a changed, unlisted, blocked or filtered public byline to the composer.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn only_the_current_listed_visible_public_card_can_be_chosen() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    let mut indexer = Indexer::start(pool.clone(), &archive).await.unwrap();
    let time = "2026-12-01T00:00:00.000Z";
    let card = json!({"$type":"at.motet.pilot.character","name":"Café","createdAt":time});
    let listing = json!({"$type":"at.motet.pilot.worldCharacter","author":OWNER,"rkey":CARD,"createdAt":time});
    let request = status(WORLD, "gate", PLAYER, false);
    let mut response = controls();
    response["membersOnly"] = json!(false);
    response["grants"][0].as_object_mut().unwrap().remove("revision");
    response["grants"][0]["cid"] = json!(cid(&card));
    let reply = checked(&request, response).unwrap();
    indexer.ingest(&[record(OWNER, CARD, card)]).await.unwrap();
    assert!(!available(&pool, &request, &reply).await);
    indexer
        .ingest(&[record(WORLD, &format!("{OWNER}.{CARD}"), listing)])
        .await
        .unwrap();
    assert!(available(&pool, &request, &reply).await);
    let mut stale = reply.clone();
    stale.grants[0].cid = Some(cid(&json!({"older": true})));
    assert!(!available(&pool, &request, &stale).await);
    let account = |active| Event::Account {
        did: OWNER.into(),
        active,
        status: None,
    };
    indexer.ingest(&[account(false)]).await.unwrap();
    assert!(!available(&pool, &request, &reply).await);
    indexer.ingest(&[account(true)]).await.unwrap();
    for (blocked, words, expected) in [
        (vec![OWNER], vec![], false),
        (vec![], vec!["CAFE\u{301}"], false),
        (vec![], vec![], true),
    ] {
        sqlx::query(
            "INSERT INTO service.moderation_safety(actor, revision, muted, blocked, words, content, spoilers) \
             VALUES ($1,gen_random_uuid(),'{}',$2,$3,'show','warn') ON CONFLICT (actor) DO UPDATE \
             SET blocked = excluded.blocked, words = excluded.words",
        )
        .bind(PLAYER)
        .bind(blocked)
        .bind(words)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(available(&pool, &request, &reply).await, expected);
    }
}

fn owner_controls() -> Value {
    json!({
        "actor":OWNER, "world":WORLD, "scene":"gate", "membersOnly":false,
        "revision":REV, "sceneCid":cid(&json!({"gate":true})), "canAsk":true, "canAssign":true,
        "players":[PLAYER], "grants":[],
        "cards":[{"card":CARD, "author":OWNER, "name":"Keeper", "cid":cid(&json!({"name":"Keeper"}))}],
        "prompts":[{"prompt":GRANT, "target":PLAYER, "roll":{"count":1,"sides":6,"modifier":0}}]
    })
}

/// A delegate may still request rolls, but cannot lend a card. Distinguish
/// that denial from an unavailable card on an otherwise authorized retry.
#[test]
fn a_missing_approval_cannot_stand_in_for_assignment_permission() {
    let request = status(WORLD, "gate", OWNER, false);
    let pin = |value| assignment_card(checked(&request, value)?, CARD);
    let mut reply = owner_controls();
    assert!(pin(reply.clone()).is_ok());
    reply["cards"][0]["card"] = json!(GRANT);
    assert_eq!(pin(reply.clone()), Err(conflict()));
    reply["cards"] = json!([]);
    assert_eq!(pin(reply.clone()), Err(conflict()));
    reply["canAssign"] = json!(false);
    reply.as_object_mut().unwrap().remove("cards");
    assert_eq!(pin(reply), Err(forbidden()));
}

async fn release_state() -> State {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let archive = Archive::new(Arc::new(InMemory::new()), "archive");
    Indexer::start(pool.clone(), &archive).await.unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signing = keys.path().join("signing");
    let session = keys.path().join("session");
    std::fs::write(&signing, [1; 32]).unwrap();
    std::fs::write(&session, [2; 32]).unwrap();
    let fetcher = Fetcher::new(Policy::default()).unwrap();
    let resolver: Arc<dyn IdentityResolver> = Arc::new(DidResolver::new(fetcher.clone(), "https://plc.example.test"));
    let client = Arc::new(
        Client::new(
            fetcher.clone(),
            Arc::clone(&resolver),
            "https://tenor.example.test",
            WORLD,
        )
        .unwrap(),
    );
    let auth = auth::Server::new(
        pool.clone(),
        "https://app.example.test".into(),
        "https://pds.example.test".into(),
        &signing,
        &session,
        fetcher,
        resolver,
    )
    .unwrap();
    State { pool, auth, client }
}

/// A conversion that rolls back can still outlast the login. Checking only
/// before the wait leaks requests, even if the filter removes every card.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn sign_out_during_release_withholds_status_and_keeps_an_assignment_uncertain() {
    let state = release_state().await;
    let target = state.client.default_target();
    let read = status(WORLD, "gate", OWNER, false);
    let write = SceneToolsInput {
        action: "assign".into(),
        target: Some(PLAYER.into()),
        card: Some(CARD.into()),
        op: Some(GRANT.into()),
        revision: Some(REV.into()),
        scene_cid: Some(cid(&json!({"gate":true}))),
        ..read.clone()
    };
    for (request, expected) in [(read, XrpcError::AuthRequired), (write, upstream())] {
        let expires = Utc::now() + chrono::Duration::minutes(10);
        let grant = auth::pds::Grant {
            did: OWNER.into(),
            handle: "owner.test".into(),
            pds: "https://pds.example.test".into(),
            issuer: "https://pds.example.test".into(),
            token_endpoint: "https://pds.example.test/token".into(),
            revocation_endpoint: None,
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_at: expires.timestamp(),
            scope: format!("atproto rpc:{}?aud=*", host::NSID),
            dpop_private_key: vec![1; 32],
        };
        let store = state.auth.members_world_seal();
        let cookie = store.create_session(&grant, expires).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("__Host-motet_session={cookie}").parse().unwrap(),
        );
        headers.insert("x-motet-account", OWNER.parse().unwrap());
        let session = management::BrowserSession {
            reference: SessionRef::from_cookie(&cookie).unwrap(),
            headers: &headers,
            actor: OWNER,
        };
        let reply = checked(&request, owner_controls()).unwrap();
        let release = || release_public(&state, &session, target, &request, reply.clone());
        let current = release().await.unwrap();
        assert_eq!(current.prompts, reply.prompts);
        assert_eq!(current.cards, Some(vec![]));

        let mut tx = state.pool.begin().await.unwrap();
        sqlx::query("UPDATE service.public_read_epoch SET epoch = epoch + 1")
            .execute(&mut *tx)
            .await
            .unwrap();
        let mut pending = Box::pin(release());
        let waiting = async {
            while !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
            )
            .fetch_one(&mut *tx)
            .await
            .unwrap()
            {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            result = &mut pending => panic!("released without waiting: {result:?}"),
            result = tokio::time::timeout(std::time::Duration::from_secs(10), waiting) => result.unwrap(),
        }
        store.revoke(&cookie).await.unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(pending.await, Err(expected));
    }
}
