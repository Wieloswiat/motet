use std::sync::{Arc, Mutex};

use atproto_identity::key::to_public;
use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use motet_lexicons::at_motet_pilot_play_characterreview::NSID;
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
use motet_lexicons::at_motet_pilot_play_managecharacter::NSID as LISTING;
use motet_lexicons::at_motet_pilot_play_membercharacters::NSID as SHEETS;
use motet_tenor::{repo, spaces};
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SET_CAST, STRANGER, WORLD, WRITE_MEMBERSHIP, gm_roles,
    management, member_characters::create, membership, private_admission::members_play, private_input, turns::succeed,
    write,
};

async fn call(f: &Fixture, body: Value, actor: &str) -> Value {
    succeed(f, NSID, body, actor).await
}

fn list(private: bool) -> Value {
    json!({"world":WORLD,"membersOnly":private,"action":"list"})
}

pub(super) async fn enable(f: &Fixture, private: bool) -> Value {
    let settings = call(f, list(private), OWNER).await;
    let version = settings.get("version").expect("review settings include a version");
    let change = json!({"world":WORLD,"membersOnly":private,"action":"enable","op":"enable","version":version});
    assert_eq!(f.post(NSID, change.clone(), GM).await.0, StatusCode::FORBIDDEN);
    call(f, change, OWNER).await
}

pub(super) fn review(table: &Value, entry: &Value, action: &str) -> Value {
    let private = table
        .get("membersOnly")
        .and_then(Value::as_bool)
        .expect("review lists specify visibility");
    let pin = if private { "revision" } else { "cid" };
    let version = entry.get(pin).expect("card identifies an exact version");
    json!({"world":WORLD,"membersOnly":private,"action":action,"op":action,
        "version":table["version"],"author":entry["author"],"id":entry["id"],(pin):version})
}

fn assign(entry: &Value, op: &str) -> Value {
    let mut open = private_input(op);
    let fields = open.as_object_mut().expect("scene fields");
    fields.insert(
        "memberCharacters".into(),
        json!([{"id":entry["id"],"revision":entry["revision"]}]),
    );
    open
}

/// Replaying an approval must not undo retirement, and approval by ID alone
/// would let an author replace an approved sheet before the next scene.
#[tokio::test]
async fn only_the_approved_revision_can_join_new_casts() {
    let mut f = members_play().await;
    let table = enable(&f, true).await;
    let card = create(&f, PLAYER, "Harbour").await;
    let request = review(&table, &card, "request");
    assert!(!f.post(NSID, request.clone(), MEMBER).await.0.is_success());
    let pending = call(&f, request, PLAYER).await;
    assert_eq!(call(&f, list(true), GM).await["entries"], json!([]));
    let open = assign(&card, "first");
    assert_eq!(f.post(OPEN_MEMBERS, open.clone(), GM).await.0, StatusCode::CONFLICT);
    let approve = review(&pending, &card, "approve");
    assert_eq!(f.post(NSID, approve.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let approved = call(&f, approve.clone(), OWNER).await;
    let (status, receipt) = f.post(OPEN_MEMBERS, open.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    let retired = call(&f, review(&approved, &card, "retire"), PLAYER).await;
    f.reopen().await;
    let retried = call(&f, approve.clone(), OWNER).await;
    assert_eq!(retried["entries"][0]["status"], "retired");
    assert_eq!(retried["version"], retired["version"]);
    assert_eq!(f.post(OPEN_MEMBERS, open, GM).await, (status, receipt));
    assert_eq!(
        f.post(OPEN_MEMBERS, assign(&card, "new"), GM).await.0,
        StatusCode::CONFLICT
    );
    let mut restore = review(&retired, &card, "reinstate");
    restore["op"] = approve["op"].clone();
    assert_eq!(f.post(NSID, restore, OWNER).await.0, StatusCode::CONFLICT);
    call(&f, review(&retired, &card, "reinstate"), OWNER).await;
    assert_eq!(
        f.post(OPEN_MEMBERS, assign(&card, "restored"), GM).await.0,
        StatusCode::OK
    );

    let edit = json!({"world":WORLD,"action":"update","op":"rename","name":"Isle",
        "id":card["id"],"revision":card["revision"]});
    let (status, edited) = f.post(SHEETS, edit, PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let changed = &edited["entries"][0];
    assert_eq!(
        f.post(OPEN_MEMBERS, assign(changed, "edited"), GM).await.0,
        StatusCode::CONFLICT
    );
    let current = call(&f, list(true), OWNER).await;
    assert_eq!(current["entries"], json!([]));
    let mut stale = review(&current, &card, "request");
    stale["op"] = "again".into();
    assert_eq!(f.post(NSID, stale, PLAYER).await.0, StatusCode::CONFLICT);
}

/// A reader or a former reviewer must not obtain another player's request
/// using a read token, a remembered operation ID or the public audience.
#[tokio::test]
async fn revocation_hides_requests_and_archive_still_allows_withdrawal() {
    let f = members_play().await;
    let roster = gm_roles::join(&f).await;
    let table = enable(&f, true).await;
    let card = create(&f, PLAYER, "Tern").await;
    let pending = call(&f, review(&table, &card, "request"), PLAYER).await;
    let decline = review(&pending, &card, "decline");
    let grant = gm_roles::set(&roster, "appoint", &["characters"]);
    let appointed = succeed(&f, DUTIES, grant, OWNER).await;
    let token = f.token(STRANGER, WORLD, NSID);
    let (status, reply) = f.post_token(NSID, list(true), &token).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["entries"], pending["entries"]);
    assert_eq!(
        f.post_token(NSID, decline.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    let declined = call(&f, decline.clone(), STRANGER).await;
    succeed(&f, DUTIES, gm_roles::set(&appointed, "revoke", &[]), OWNER).await;
    assert_eq!(f.post(NSID, list(false), STRANGER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, list(true), STRANGER).await["entries"], json!([]));
    assert_eq!(f.post(NSID, decline, STRANGER).await.0, StatusCode::FORBIDDEN);
    let mut new_request = review(&declined, &card, "request");
    new_request["op"] = "again".into();
    let renewed = call(&f, new_request, PLAYER).await;
    assert_eq!(
        f.post(NSID, review(&pending, &card, "approve"), OWNER).await.0,
        StatusCode::CONFLICT
    );
    management::archive(&f).await;
    assert_eq!(
        f.post(NSID, review(&renewed, &card, "approve"), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let cleared = call(&f, review(&renewed, &card, "withdraw"), PLAYER).await;
    assert_eq!(cleared["entries"], json!([]));
}

/// A returning member keeps their card but not its approval. Comparing only
/// the member DID or even the membership CID would restore the old grant.
#[tokio::test]
async fn identical_rejoin_does_not_restore_review() {
    let f = members_play().await;
    let table = enable(&f, true).await;
    let card = create(&f, PLAYER, "Keeper").await;
    let pending = call(&f, review(&table, &card, "request"), PLAYER).await;
    let approve = review(&pending, &card, "approve");
    call(&f, approve.clone(), OWNER).await;

    let member = write(
        WRITE_MEMBERSHIP,
        PLAYER,
        &membership(PLAYER, &["player", spaces::WORLD_MEMBER_ROLE]),
    );
    let mut remove = member.clone();
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    assert_eq!(f.post(NSID, list(true), PLAYER).await.0, StatusCode::FORBIDDEN);
    f.admin(vec![member]).await;
    assert_eq!(call(&f, approve, OWNER).await["entries"], json!([]));
    let sheet = json!({"world":WORLD,"action":"get","id":card["id"]});
    assert_eq!(succeed(&f, SHEETS, sheet, PLAYER).await["entries"], json!([card]));
    assert_eq!(
        f.post(OPEN_MEMBERS, assign(&card, "return"), GM).await.0,
        StatusCode::CONFLICT
    );
}

async fn recreate_player_role(f: &Fixture) {
    let role = write("group.opensocial.role", "player", &json!({"displayName":"Player"}));
    let mut retire = role.clone();
    retire.action = OpAction::Delete;
    retire.value = None;
    f.admin(vec![retire]).await;
    f.admin(vec![role]).await;
}

/// The baseline role alone does not grant roster access. Restoring a role
/// that granted it must not restore a review or erase other players' requests.
#[tokio::test]
async fn recreating_the_roster_role_clears_only_the_affected_private_reviews() {
    let f = members_play().await;
    let read = "space:group.opensocial.members?skey=self&collection=*&action=read";
    let grants = json!({"public":false,"grants":[
        {"role":"owner","scopes":[read]}, {"role":"gm","scopes":[read]}, {"role":"player","scopes":[read]}
    ]});
    let mut access = write("group.opensocial.access", "self", &grants);
    access.action = OpAction::Update;
    f.admin(vec![access]).await;
    let table = enable(&f, true).await;
    let card = create(&f, PLAYER, "Tern").await;
    let pending = call(&f, review(&table, &card, "request"), PLAYER).await;
    let approved = call(&f, review(&pending, &card, "approve"), OWNER).await;
    let other = create(&f, GM, "Gull").await;
    let continuing = call(&f, review(&approved, &other, "request"), GM).await;

    recreate_player_role(&f).await;
    let current = call(&f, list(true), OWNER).await;
    assert_eq!(current["entries"], continuing["entries"]);
    assert_ne!(current["version"], continuing["version"]);
    assert_eq!(call(&f, list(true), PLAYER).await["entries"], json!([]));
    assert_eq!(
        f.post(OPEN_MEMBERS, assign(&card, "new"), GM).await.0,
        StatusCode::CONFLICT
    );
    let withdrawn = call(&f, review(&current, &other, "withdraw"), GM).await;
    assert_eq!(withdrawn["entries"], json!([]));
}

pub(super) fn public_card(author: &str) -> (Value, Value) {
    let id = "3jzfcijpj2z2a";
    let uri = format!("at://{author}/at.motet.pilot.character/{id}");
    let record = json!({"$type":"at.motet.pilot.character","name":"Isle","createdAt":"2026-10-26T00:00:00Z"});
    let bytes = repo::record_from_json(&record).expect("valid public character record");
    let cid = atproto_dasl::cid::compute_cid(&bytes).to_string();
    let card = json!({"author":author,"id":id,"cid":cid});
    (card, json!({"uri":uri,"cid":cid,"value":record}))
}

/// A read-time filter alone would bring back the approval on rejoining.
/// The same card may still speak in its existing cast after a restart.
#[tokio::test]
async fn recreating_the_last_role_cannot_restore_public_approval() {
    let mut f = Fixture::public().await;
    let table = enable(&f, false).await;
    let (card, record) = public_card(PLAYER);
    let uri = record["uri"].as_str().unwrap().to_owned();
    let server = serve_card(&f, PLAYER, Arc::new(Mutex::new(record))).await;
    let listing = json!({"world":WORLD,"action":"add","author":PLAYER,"rkey":card["id"],"op":"list"});
    succeed(&f, LISTING, listing, PLAYER).await;
    let pending = call(&f, review(&table, &card, "request"), PLAYER).await;
    let approve = review(&pending, &card, "approve");
    call(&f, approve.clone(), OWNER).await;
    let mut open = json!({"op":"first","world":WORLD,"title":"Harbour","cast":[PLAYER],"characters":[uri]});
    let opened = succeed(&f, OPEN, open.clone(), GM).await;

    recreate_player_role(&f).await;
    f.reopen().await;
    assert_eq!(call(&f, approve, OWNER).await["entries"], json!([]));
    open["op"] = "second".into();
    assert_eq!(f.post(OPEN, open, GM).await.0, StatusCode::CONFLICT);
    server.abort();
    f.repos.character = Some(uri);
    let admission = f.admit(opened["scene"].as_str().unwrap(), PLAYER, "return").await;
    assert_eq!(admission["status"], "admitted");
}

pub(super) async fn serve_card(f: &Fixture, author: &str, body: Arc<Mutex<Value>>) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a free loopback port");
    let endpoint = format!("http://{}", listener.local_addr().expect("bound listener address"));
    let public = to_public(&f.signing).expect("valid signing key").to_string();
    let multibase = public.strip_prefix("did:key:").expect("public key is a did:key");
    f.plc.set_document(
        author,
        json!({
            "id":author,
            "verificationMethod":[{"id":format!("{author}#atproto"),"controller":author,"type":"Multikey",
                "publicKeyMultibase":multibase}],
            "service":[{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":endpoint}]
        }),
    );
    let router = Router::new().route(
        "/xrpc/com.atproto.repo.getRecord",
        get(move || async move { Json(body.lock().expect("character record lock").clone()) }),
    );
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve the public character record");
    })
}

/// Trusting the PDS response's CID instead of hashing its entire card would
/// approve an edit. Checking every role on every edit would strand old casts.
#[tokio::test]
async fn public_assignments_require_the_actual_approved_card_but_not_for_retained_roles() {
    let f = Fixture::public().await;
    let table = enable(&f, false).await;
    let (card, record) = public_card(PLAYER);
    let uri = record["uri"].as_str().unwrap().to_owned();
    let body = Arc::new(Mutex::new(record));
    let server = serve_card(&f, PLAYER, Arc::clone(&body)).await;
    let request = review(&table, &card, "request");
    assert_eq!(f.post(NSID, request.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    let mut listing = json!({"world":WORLD,"action":"add","author":PLAYER,"rkey":card["id"],"op":"list"});
    let (status, listed) = f.post(LISTING, listing.clone(), PLAYER).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let pending = call(&f, request, PLAYER).await;
    let approve = review(&pending, &card, "approve");
    body.lock().unwrap()["value"]["extension"] = true.into();
    assert_eq!(f.post(NSID, approve.clone(), OWNER).await.0, StatusCode::CONFLICT);
    body.lock().unwrap()["value"]
        .as_object_mut()
        .unwrap()
        .remove("extension");
    let approved = call(&f, approve.clone(), OWNER).await;
    let mut open = json!({"op":"cast","world":WORLD,"title":"Harbour","cast":[PLAYER],"characters":[uri]});
    let (status, receipt) = f.post(OPEN, open.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    body.lock().unwrap()["value"]["name"] = "Changed".into();
    assert_eq!(f.post(OPEN, open.clone(), GM).await, (status, receipt.clone()));
    open["op"] = "next".into();
    assert_eq!(f.post(OPEN, open, GM).await.0, StatusCode::CONFLICT);
    server.abort();
    assert_eq!(call(&f, approve, OWNER).await, approved);

    listing["action"] = "remove".into();
    listing["op"] = "unlist".into();
    listing["swapRecord"] = listed["listingCid"].clone();
    assert_eq!(f.post(LISTING, listing, PLAYER).await.0, StatusCode::OK);
    assert_eq!(call(&f, list(false), OWNER).await["entries"], json!([]));
    let mut edit = json!({"op":"keep","world":WORLD,"scene":receipt["scene"],"cast":[PLAYER,MEMBER],
        "swapRecord":receipt["cid"],"characters":[uri]});
    let (status, kept) = f.post(SET_CAST, edit.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    edit["op"] = "clear".into();
    edit["swapRecord"] = kept["cid"].clone();
    edit["characters"] = json!([]);
    let (status, cleared) = f.post(SET_CAST, edit.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    edit["op"] = "re-add".into();
    edit["swapRecord"] = cleared["cid"].clone();
    edit["characters"] = json!([uri]);
    assert_eq!(f.post(SET_CAST, edit, GM).await.0, StatusCode::CONFLICT);
}
