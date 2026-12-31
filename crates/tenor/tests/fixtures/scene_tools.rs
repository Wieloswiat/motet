use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use atproto_record::tid::Tid;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use motet_lexicons::at_motet_pilot_play_characterreview::NSID as REVIEW;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
use motet_lexicons::at_motet_pilot_play_managecharacter::NSID as LISTING;
use motet_lexicons::at_motet_pilot_play_scenetools::NSID;
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::{
    ADMIT, Fixture, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SET_CAST, STRANGER, WORLD, WRITE_MEMBERSHIP,
    character_review::{enable, public_card, review, serve_card},
    gm_roles, invited, management,
    member_characters::create,
    membership,
    private_admission::{members_play, personal_pds, submit},
    private_input,
    turns::{remove_player, succeed},
    write,
};

pub(super) fn status(scene: &Value, actor: &str, private: bool) -> Value {
    json!({"actor":actor,"world":WORLD,"scene":scene["scene"],"membersOnly":private,"action":"status"})
}

fn edit(snapshot: &Value, action: &str) -> Value {
    json!({"actor":snapshot["actor"],"world":WORLD,"scene":snapshot["scene"],"membersOnly":snapshot["membersOnly"],
        "action":action,"op":Tid::new().encode(),"revision":snapshot["revision"],"sceneCid":snapshot["sceneCid"]})
}

pub(super) fn ask(snapshot: &Value) -> Value {
    let mut form = edit(snapshot, "ask");
    let fields = form.as_object_mut().expect("scene tools input");
    fields.insert("target".into(), PLAYER.into());
    fields.insert("roll".into(), json!({"count":2,"sides":6,"modifier":1}));
    form
}

async fn open(f: &Fixture) -> Value {
    let form = json!({"world":WORLD,"op":"open","title":"Morning","cast":[PLAYER,MEMBER]});
    succeed(f, OPEN, form, OWNER).await
}

/// Even an identical replacement belongs to a different prompt. A stale
/// decline, an old receipt or a reappointed delegate must not restore it.
#[tokio::test]
async fn only_the_current_player_or_manager_can_clear_a_request() {
    let mut f = Fixture::public().await;
    let roster = gm_roles::join(&f).await;
    let appointed = succeed(&f, DUTIES, gm_roles::set(&roster, "appoint", &["scenes"]), OWNER).await;
    let scene = open(&f).await;
    let form = status(&scene, STRANGER, false);
    let token = f.token(STRANGER, WORLD, NSID);
    let (code, manager) = f.post_token(NSID, form, &token).await;
    assert_eq!(code, StatusCode::OK, "{manager}");
    let first = ask(&manager);
    assert_eq!(f.post_token(NSID, first.clone(), &token).await.0, StatusCode::FORBIDDEN);
    assert!(!f.post(NSID, first.clone(), PLAYER).await.0.is_success());
    let asked = succeed(&f, NSID, first.clone(), STRANGER).await;
    let other = succeed(&f, NSID, status(&scene, MEMBER, false), MEMBER).await;
    assert_eq!(other["prompts"], json!([]));
    assert!(other.get("players").is_none());
    let mut decline = edit(&other, "decline");
    decline["prompt"] = asked.pointer("/prompts/0/prompt").expect("first prompt").clone();
    assert_eq!(f.post(NSID, decline.clone(), MEMBER).await.0, StatusCode::CONFLICT);
    decline["actor"] = PLAYER.into();
    let replaced = succeed(&f, NSID, ask(&asked), STRANGER).await;
    let replacement = replaced.pointer("/prompts/0/prompt").expect("replacement prompt");
    assert_ne!(&decline["prompt"], replacement);
    assert_eq!(f.post(NSID, decline.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    decline["revision"] = replaced["revision"].clone();
    assert_eq!(f.post(NSID, decline.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    decline["prompt"] = replacement.clone();
    let cleared = succeed(&f, NSID, decline, PLAYER).await;
    assert_eq!(cleared["prompts"], json!([]));
    f.reopen().await;
    let current = succeed(&f, NSID, first, STRANGER).await;
    assert_eq!(current["prompts"], json!([]));
    let renewed = ask(&current);
    let prompted = succeed(&f, NSID, renewed.clone(), STRANGER).await;
    let mut cancel = edit(&prompted, "cancel");
    cancel["target"] = PLAYER.into();
    cancel["op"] = renewed["op"].clone();
    assert_eq!(f.post(NSID, cancel.clone(), STRANGER).await.0, StatusCode::CONFLICT);
    cancel["op"] = Tid::new().encode().into();
    let canceled = succeed(&f, NSID, cancel, STRANGER).await;
    assert_eq!(canceled["prompts"], json!([]));
    let renewed = ask(&canceled);
    succeed(&f, NSID, renewed.clone(), STRANGER).await;
    let removed = succeed(&f, DUTIES, gm_roles::set(&appointed, "revoke", &[]), OWNER).await;
    assert_eq!(f.post(NSID, renewed.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    succeed(&f, DUTIES, gm_roles::set(&removed, "restore", &["scenes"]), OWNER).await;
    assert_eq!(succeed(&f, NSID, renewed, STRANGER).await["prompts"], json!([]));
}

/// An old cast or membership can be restored byte for byte. Checking only
/// today's record CIDs could allow a removed player to spend the old request.
#[tokio::test]
async fn an_identical_rejoin_or_recast_cannot_revive_a_request() {
    let f = Fixture::public().await;
    let scene = open(&f).await;
    let form = status(&scene, OWNER, false);
    let start = succeed(&f, NSID, form.clone(), OWNER).await;
    let first = succeed(&f, NSID, ask(&start), OWNER).await;
    let member = write(WRITE_MEMBERSHIP, PLAYER, &membership(PLAYER, &["player"]));
    remove_player(&f).await;
    f.admin(vec![member]).await;
    assert_eq!(f.post(NSID, ask(&first), OWNER).await.0, StatusCode::CONFLICT);
    let current = succeed(&f, NSID, form.clone(), OWNER).await;
    assert_eq!(current["prompts"], json!([]));
    succeed(&f, NSID, ask(&current), OWNER).await;
    let mut cast =
        json!({"world":WORLD,"scene":scene["scene"],"op":"remove","swapRecord":scene["cid"],"cast":[OWNER,MEMBER]});
    let removed = succeed(&f, SET_CAST, cast.clone(), OWNER).await;
    cast["op"] = "restore".into();
    cast["swapRecord"] = removed["cid"].clone();
    cast["cast"] = json!([OWNER, PLAYER, MEMBER]);
    succeed(&f, SET_CAST, cast, OWNER).await;
    let restored = succeed(&f, NSID, form, OWNER).await;
    assert_eq!(restored["prompts"], json!([]));
    management::archive(&f).await;
    assert!(!f.post(NSID, ask(&restored), OWNER).await.0.is_success());
}

fn assign(menu: &Value, card: &Value, player: &str) -> Value {
    let mut assignment = edit(menu, "assign");
    let fields = assignment.as_object_mut().expect("scene tools input");
    fields.insert("target".into(), player.into());
    fields.insert("card".into(), card.get("id").expect("card has an ID").clone());
    assignment
}

pub(super) async fn public_assignment(f: &Fixture, card: &Value) -> (Value, Value) {
    let table = enable(f, false).await;
    let roster = gm_roles::join(f).await;
    succeed(
        f,
        DUTIES,
        gm_roles::set(&roster, "appoint", &["scenes", "characters"]),
        OWNER,
    )
    .await;
    let listing = json!({"world":WORLD,"action":"add","author":OWNER,"rkey":card["id"],"op":"list"});
    succeed(f, LISTING, listing, OWNER).await;
    let pending = succeed(f, REVIEW, review(&table, card, "request"), OWNER).await;
    succeed(f, REVIEW, review(&pending, card, "approve"), OWNER).await;
    let scene = open(f).await;
    let menu = succeed(f, NSID, status(&scene, OWNER, false), OWNER).await;
    (scene, assign(&menu, card, PLAYER))
}

/// A PDS can return the same URI, name and claimed CID but different data.
/// Once observed, restoring the old record cannot restore a revoked grant.
#[tokio::test]
async fn public_npc_rechecks_the_whole_owner_card_including_extensions() {
    let f = Fixture::public().await;
    let (card, record) = public_card(OWNER);
    let body = Arc::new(Mutex::new(record.clone()));
    let server = serve_card(&f, OWNER, Arc::clone(&body)).await;
    let (scene, assignment) = public_assignment(&f, &card).await;
    let mut forged = assignment.clone();
    forged["actor"] = STRANGER.into();
    assert_eq!(f.post(NSID, forged, STRANGER).await.0, StatusCode::FORBIDDEN);
    let delegate = succeed(&f, NSID, status(&scene, STRANGER, false), STRANGER).await;
    assert!(delegate.get("cards").is_none());
    let sent = succeed(&f, NSID, assignment.clone(), OWNER).await;
    let grant = sent.pointer("/grants/0").expect("current grant");
    assert_eq!(grant["name"], record["value"]["name"]);
    let mut check = status(&scene, PLAYER, false);
    check["action"] = "check".into();
    check["grant"] = grant["grant"].clone();
    succeed(&f, NSID, check.clone(), PLAYER).await;
    body.lock().expect("card")["value"]["extension"] = true.into();
    assert_eq!(f.post(NSID, check.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    *body.lock().expect("card") = record;
    assert_eq!(succeed(&f, NSID, assignment, OWNER).await["grants"], json!([]));
    assert_eq!(f.post(NSID, check, PLAYER).await.0, StatusCode::CONFLICT);
    server.abort();
}

#[derive(Default)]
struct CardRead {
    withdraw: AtomicBool,
    unavailable: AtomicBool,
    started: Notify,
    release: Notify,
}

impl CardRead {
    async fn serve(f: &Fixture, record: Value) -> (Arc<Self>, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the card server");
        invited::document(
            f,
            OWNER,
            &format!("http://{}", listener.local_addr().expect("card server address")),
        );
        let read = Arc::new(Self::default());
        let gate = Arc::clone(&read);
        let router = Router::new().route(
            "/xrpc/com.atproto.repo.getRecord",
            get(move |Query(query): Query<BTreeMap<String, String>>| async move {
                // The second card deliberately has identical bytes, but a different key.
                let mut record = record;
                let key = query.get("rkey").expect("requested card key");
                let uri = format!("at://{OWNER}/at.motet.pilot.character/{key}");
                let current = record.get_mut("uri").expect("card URI");
                if *current != uri {
                    *current = uri.into();
                } else if gate.withdraw.swap(false, Ordering::SeqCst) {
                    gate.started.notify_one();
                    gate.release.notified().await;
                    return (StatusCode::BAD_REQUEST, Json(json!({"error":"RecordNotFound"})));
                } else if gate.unavailable.load(Ordering::SeqCst) {
                    return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error":"Unavailable"})));
                }
                (StatusCode::OK, Json(record))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.expect("serve card reads") });
        (read, server)
    }

    async fn during(&self, f: &Fixture, scene: &Value, reader: &str, change: impl Future<Output = Value>) -> Value {
        self.withdraw.store(true, Ordering::SeqCst);
        let check = f.post(NSID, status(scene, reader, false), reader);
        tokio::pin!(check);
        tokio::select! {
            () = self.started.notified() => {}
            result = &mut check => panic!("expected a public card read, got {result:?}"),
        }
        let changed = change.await;
        self.release.notify_one();
        assert_eq!(check.await.0, StatusCode::CONFLICT);
        changed
    }
}

/// An unrelated prompt must not mask a withdrawal. The same late response
/// must not invalidate a fresh assignment of the very same card.
#[tokio::test]
async fn a_late_withdrawal_retires_only_the_assignment_that_was_checked() {
    let mut f = Fixture::public().await;
    let (card, record) = public_card(OWNER);
    let (read, server) = CardRead::serve(&f, record).await;
    let (scene, mut assignment) = public_assignment(&f, &card).await;
    let initial = succeed(&f, NSID, assignment.clone(), OWNER).await;
    assignment["op"] = Tid::new().encode().into();
    assignment["revision"] = initial["revision"].clone();
    let replacement = read
        .during(&f, &scene, PLAYER, succeed(&f, NSID, assignment.clone(), OWNER))
        .await;
    let replacement_id = replacement.pointer("/grants/0/grant").expect("new grant");
    assert_ne!(replacement_id, &initial["grants"][0]["grant"]);
    let player = status(&scene, PLAYER, false);
    assert_eq!(
        succeed(&f, NSID, player.clone(), PLAYER).await["grants"],
        replacement["grants"]
    );

    let delegate = succeed(&f, NSID, status(&scene, STRANGER, false), STRANGER).await;
    let request = ask(&delegate);
    let asked = read
        .during(&f, &scene, PLAYER, succeed(&f, NSID, request.clone(), STRANGER))
        .await;
    assert_eq!(asked["prompts"][0]["target"], PLAYER);
    f.reopen().await;
    let current = succeed(&f, NSID, player, PLAYER).await;
    assert_eq!(current["grants"], json!([]));
    assert_eq!(current["prompts"], asked["prompts"]);
    assert_eq!(succeed(&f, NSID, request, STRANGER).await["prompts"], asked["prompts"]);
    assert_eq!(succeed(&f, NSID, assignment, OWNER).await["grants"], json!([]));
    server.abort();
}

/// Rechecking only identical picker lists loses an observed withdrawal
/// when the owner approves an unrelated card during the read.
#[tokio::test]
async fn approving_another_card_cannot_restore_a_withdrawn_loan() {
    let mut f = Fixture::public().await;
    let (card, record) = public_card(OWNER);
    let (read, server) = CardRead::serve(&f, record).await;
    let (scene, assignment) = public_assignment(&f, &card).await;
    let lent = succeed(&f, NSID, assignment, OWNER).await;
    let asked = succeed(&f, NSID, ask(&lent), OWNER).await;
    let mut other = card.clone();
    other["id"] = Tid::new().encode().into();
    let listing = json!({"world":WORLD,"action":"add","author":OWNER,"rkey":other["id"],"op":"second"});
    succeed(&f, LISTING, listing, OWNER).await;
    let list = json!({"world":WORLD,"membersOnly":false,"action":"list"});
    let table = succeed(&f, REVIEW, list, OWNER).await;
    let mut request = review(&table, &other, "request");
    request["op"] = "second-request".into();
    let pending = succeed(&f, REVIEW, request, OWNER).await;
    let mut approve = review(&pending, &other, "approve");
    approve["op"] = "second-approval".into();
    read.during(&f, &scene, OWNER, succeed(&f, REVIEW, approve, OWNER))
        .await;
    f.reopen().await;
    let current = succeed(&f, NSID, status(&scene, OWNER, false), OWNER).await;
    assert_eq!(current["cards"].as_array().unwrap().len(), 2);
    assert_eq!(current["grants"], json!([]));
    assert_eq!(current["prompts"], asked["prompts"]);
    let renewed = succeed(&f, NSID, assign(&current, &card, PLAYER), OWNER).await;
    assert_ne!(renewed["grants"][0]["grant"], lent["grants"][0]["grant"]);
    server.abort();
}

/// A failed PDS read cannot authorize or silently revoke a loan, and
/// cannot prevent the player from declining a separate roll request.
#[tokio::test]
async fn an_unavailable_card_blocks_borrowing_but_not_rolls_or_revocation() {
    let f = Fixture::public().await;
    let (card, record) = public_card(OWNER);
    let (read, server) = CardRead::serve(&f, record).await;
    let (scene, assignment) = public_assignment(&f, &card).await;
    let lent = succeed(&f, NSID, assignment, OWNER).await;
    read.unavailable.store(true, Ordering::SeqCst);
    let asked = succeed(&f, NSID, ask(&lent), OWNER).await;
    assert_eq!(asked["cards"], json!([]));
    assert_eq!(asked["grants"], json!([]));
    assert_eq!(
        f.post(NSID, assign(&asked, &card, MEMBER), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let mut check = status(&scene, PLAYER, false);
    check["action"] = "check".into();
    check["prompt"] = asked["prompts"][0]["prompt"].clone();
    check["roll"] = asked["prompts"][0]["roll"].clone();
    let player = succeed(&f, NSID, check.clone(), PLAYER).await;
    assert_eq!(player["grants"], json!([]));
    check["grant"] = lent["grants"][0]["grant"].clone();
    assert_eq!(f.post(NSID, check.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    read.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(succeed(&f, NSID, check, PLAYER).await["grants"], lent["grants"]);
    read.unavailable.store(true, Ordering::SeqCst);
    let mut decline = edit(&player, "decline");
    decline["prompt"] = player["prompts"][0]["prompt"].clone();
    let declined = succeed(&f, NSID, decline, PLAYER).await;
    assert_eq!(declined["prompts"], json!([]));
    let owner = succeed(&f, NSID, status(&scene, OWNER, false), OWNER).await;
    let mut revoke = edit(&owner, "revoke");
    revoke["target"] = PLAYER.into();
    succeed(&f, NSID, revoke, OWNER).await;
    read.unavailable.store(false, Ordering::SeqCst);
    let after = succeed(&f, NSID, status(&scene, PLAYER, false), PLAYER).await;
    assert_eq!(after["grants"], json!([]));
    assert_eq!(after["prompts"], json!([]));
    server.abort();
}

async fn approved_npc(f: &Fixture) -> (Value, Value) {
    let table = enable(f, true).await;
    let card = create(f, OWNER, "Nightwatch").await;
    let pending = succeed(f, REVIEW, review(&table, &card, "request"), OWNER).await;
    let approved = succeed(f, REVIEW, review(&pending, &card, "approve"), OWNER).await;
    (card, approved)
}

/// Changing duties must not cancel a player's incoming prompt or borrowed
/// NPC. Losing Scenes must cancel only the requests they issued as a GM.
#[tokio::test]
async fn scene_authority_and_player_choices_have_independent_lifetimes() {
    let f = members_play().await;
    let roster = gm_roles::join(&f).await;
    let (card, _) = approved_npc(&f).await;
    let mut scene = private_input("start");
    scene["cast"] = json!([STRANGER, PLAYER]);
    let opened = succeed(&f, OPEN_MEMBERS, scene, OWNER).await;
    let menu = succeed(&f, NSID, status(&opened, OWNER, true), OWNER).await;
    let lent = succeed(&f, NSID, assign(&menu, &card, STRANGER), OWNER).await;
    let mut request = ask(&lent);
    request["target"] = STRANGER.into();
    let incoming = succeed(&f, NSID, request, OWNER).await;
    let grant = gm_roles::set(&roster, "grant", &["scenes"]);
    let appointed = succeed(&f, DUTIES, grant, OWNER).await;
    let read = status(&opened, STRANGER, true);
    let manager = succeed(&f, NSID, read.clone(), STRANGER).await;
    let both = succeed(&f, NSID, ask(&manager), STRANGER).await;
    assert_eq!(both["prompts"].as_array().unwrap().len(), 2);
    let expand = gm_roles::set(&appointed, "expand", &["scenes", "lore"]);
    let expanded = succeed(&f, DUTIES, expand, OWNER).await;
    let current = succeed(&f, NSID, read.clone(), STRANGER).await;
    assert_eq!(current["prompts"], both["prompts"]);
    let revoke = gm_roles::set(&expanded, "revoke", &["lore"]);
    succeed(&f, DUTIES, revoke, OWNER).await;
    // Admission may be the first operation after revocation, with the old
    // prompt still in the scene row.
    let prompt = both["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["target"] == PLAYER)
        .unwrap();
    let space = opened["space"].as_str().unwrap().parse().unwrap();
    let (pds, task) = personal_pds(&f, space).await;
    *pds.voice.lock().unwrap() = Some(json!({"rollPrompt":prompt["prompt"], "roll":prompt["roll"]}));
    let (_, refused) = f.post(ADMIT, submit(&pds, "stale"), PLAYER).await;
    assert_eq!(refused["reason"], "InvalidCharacter", "{refused}");
    task.abort();
    let player = succeed(&f, NSID, read, STRANGER).await;
    assert_eq!(player["canAsk"], false);
    assert_eq!(player["grants"], lent["grants"]);
    assert_eq!(player["prompts"], incoming["prompts"]);
    let owner = succeed(&f, NSID, status(&opened, OWNER, true), OWNER).await;
    assert_eq!(owner["prompts"], incoming["prompts"]);
}

/// A forged NPC name cannot spend the prompt. Only admission of the exact
/// pair does, and reinstating the same sheet cannot restore the old grant.
#[tokio::test]
async fn private_admission_binds_the_owner_card_and_spends_only_the_answered_prompt() {
    let f = members_play().await;
    let (card, approved) = approved_npc(&f).await;
    let opened = succeed(&f, OPEN_MEMBERS, private_input("start"), OWNER).await;
    let menu = succeed(&f, NSID, status(&opened, OWNER, true), OWNER).await;
    let assign = assign(&menu, &card, PLAYER);
    let assigned = succeed(&f, NSID, assign.clone(), OWNER).await;
    let grant = assigned.pointer("/grants/0").expect("NPC grant");
    assert_eq!(grant["name"], card["name"]);
    assert_eq!(grant["author"], OWNER);
    let asked = succeed(&f, NSID, ask(&assigned), OWNER).await;
    let prompt = asked.pointer("/prompts/0").expect("roll request");
    let own = status(&opened, PLAYER, true);
    let mut check = own.clone();
    check["action"] = "check".into();
    check["grant"] = grant["grant"].clone();
    check["prompt"] = prompt["prompt"].clone();
    check["roll"] = prompt["roll"].clone();
    assert!(succeed(&f, NSID, check.clone(), PLAYER).await.get("cards").is_none());
    assert_eq!(
        f.post(NSID, status(&opened, PLAYER, false), PLAYER).await.0,
        StatusCode::FORBIDDEN
    );
    let (pds, task) = personal_pds(
        &f,
        opened["space"]
            .as_str()
            .expect("scene Space")
            .parse()
            .expect("valid Space URI"),
    )
    .await;
    let mut voice = json!({"register":"in-character","npc":grant,"rollPrompt":prompt["prompt"],"roll":prompt["roll"]});
    voice["npc"]["name"] = "Borrowed".into();
    *pds.voice.lock().expect("post voice") = Some(voice.clone());
    let (_, refused) = f.post(ADMIT, submit(&pds, "forged"), PLAYER).await;
    assert_eq!(refused["reason"], "InvalidCharacter", "{refused}");
    succeed(&f, NSID, check.clone(), PLAYER).await;
    voice["npc"] = grant.clone();
    *pds.voice.lock().expect("post voice") = Some(voice);
    let reply = succeed(&f, ADMIT, submit(&pds, "answer"), PLAYER).await;
    assert_eq!(reply["published"], true, "{reply}");
    assert_eq!(reply["seq"], 0);
    assert_eq!(f.post(NSID, check, PLAYER).await.0, StatusCode::CONFLICT);
    let after = succeed(&f, NSID, own.clone(), PLAYER).await;
    assert_eq!(after["prompts"], json!([]));
    assert_eq!(after.pointer("/grants/0"), Some(grant));
    let retired = succeed(&f, REVIEW, review(&approved, &card, "retire"), OWNER).await;
    succeed(&f, REVIEW, review(&retired, &card, "reinstate"), OWNER).await;
    *pds.voice.lock().expect("post voice") = Some(json!({"register":"in-character","npc":grant}));
    let (_, stale) = f.post(ADMIT, submit(&pds, "stale"), PLAYER).await;
    assert_eq!(stale["reason"], "InvalidCharacter", "{stale}");
    assert_eq!(succeed(&f, NSID, assign, OWNER).await["grants"], json!([]));
    assert_eq!(succeed(&f, NSID, own, PLAYER).await["grants"], json!([]));
    task.abort();
}
