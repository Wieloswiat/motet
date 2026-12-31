use std::sync::atomic::Ordering;

use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::jpeg::JpegEncoder;
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_membercharacters::NSID;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, OPEN_MEMBERS, OWNER, PLAYER, STRANGER, WORLD, invited, management, memberships,
    private_admission::members_play, private_input, write,
};

async fn call(f: &Fixture, body: Value, actor: &str) -> Value {
    let (status, reply) = f.post(NSID, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

pub(super) async fn create(f: &Fixture, actor: &str, name: &str) -> Value {
    let body = json!({"world":WORLD,"action":"create","op":name,"name":name});
    call(f, body, actor)
        .await
        .pointer_mut("/entries/0")
        .expect("new character")
        .take()
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(width, height))
        .expect("RGB portrait encodes as JPEG");
    bytes
}

fn list() -> Value {
    json!({"world":WORLD,"action":"list"})
}

/// Announcing support on a reader-only host could prompt clients to send an
/// unenforceable cast. An invited host must accept a real assignment instead.
#[tokio::test]
async fn only_an_opening_host_can_promise_a_private_cast() {
    async fn supports_cast(f: &Fixture) -> bool {
        let token = f.token(OWNER, WORLD, super::CONTROLS);
        let (status, reply) = f.controls(WORLD, &token).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        reply.get("memberCharacterCast").and_then(Value::as_bool) == Some(true)
    }

    let mut restricted = Fixture::with_scene_policy(true).await;
    restricted.members_play = true;
    assert!(!supports_cast(&restricted).await);
    assert!(supports_cast(&members_play().await).await);

    let mut f = Fixture::with_scene_policy(true).await;
    invited::invited(&mut f).await;
    assert!(supports_cast(&f).await);
    let entry = create(&f, OWNER, "Gull").await;
    let update = json!({"world":WORLD,"action":"update","op":"rename","name":"Tern",
        "id":entry["id"],"revision":entry["revision"]});
    let edited = call(&f, update, OWNER).await;
    let mut open = private_input("role");
    open["cast"] = json!([OWNER]);
    open["memberCharacters"] = json!([{"id":entry["id"],"revision":entry["revision"]}]);
    assert_eq!(f.post(OPEN_MEMBERS, open.clone(), OWNER).await.0, StatusCode::CONFLICT);
    open["op"] = "current-role".into();
    open["memberCharacters"][0]["revision"] = edited["entries"][0]["revision"].clone();
    let (status, receipt) = f.post(OPEN_MEMBERS, open, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
}

/// A read token cannot double as an edit. Losing a seat or the hosted account
/// blocks even a retry of the player's own previously successful request.
#[tokio::test]
async fn only_current_members_on_the_approved_host_can_read_or_retry() {
    let mut f = Fixture::with_scene_policy(true).await;
    assert!(!f.post(NSID, list(), OWNER).await.0.is_success());
    let active = invited::invited(&mut f).await;
    let (_, offer) = f.post(MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(NSID, list(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let (status, joined) = f.post(MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(status, StatusCode::OK, "{joined}");
    let token = f.token(STRANGER, WORLD, NSID);
    assert_eq!(f.post_token(NSID, list(), &token).await.0, StatusCode::OK);
    let body = json!({"world":WORLD,"action":"create","op":"once","name":"The last keeper"});
    assert_eq!(f.post_token(NSID, body.clone(), &token).await.0, StatusCode::FORBIDDEN);
    call(&f, body.clone(), STRANGER).await;
    active.store(false, Ordering::SeqCst);
    assert_eq!(f.post(NSID, body.clone(), STRANGER).await.0, StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    let leave = memberships::respond(&joined["revision"], "leave");
    assert_eq!(f.post(MEMBERSHIP, leave, STRANGER).await.0, StatusCode::OK);
    assert_eq!(f.post(NSID, body, STRANGER).await.0, StatusCode::FORBIDDEN);
    let mut public = Fixture::public().await;
    public.members_play = true;
    assert_eq!(public.post(NSID, list(), OWNER).await.0, StatusCode::FORBIDDEN);
}

async fn join(f: &Fixture, op: &str) -> Value {
    let (status, offer) = f.post(MEMBERSHIP, memberships::invite(op), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{offer}");
    let revision = offer.pointer("/invitations/0/revision").expect("new invitation");
    let mut accept = memberships::respond(revision, "accept");
    *accept.get_mut("op").expect("acceptance operation") = op.into();
    let (status, joined) = f.post(MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(status, StatusCode::OK, "{joined}");
    joined
}

/// Permission to open a scene is independent of permission to read the
/// directory. A saved selection must not reveal a name after that access ends.
#[tokio::test]
async fn assigning_a_members_character_requires_current_directory_access() {
    let f = members_play().await;
    let entry = create(&f, PLAYER, "Gull").await;
    let mut open = private_input("with-character");
    open["memberCharacters"] = json!([{"id":entry["id"],"revision":entry["revision"]}]);
    assert_eq!(call(&f, list(), GM).await["entries"], json!([entry]));
    let grants = json!({"public":false,"grants":[
        {"role":"player","scopes":["space:group.opensocial.members?skey=self&collection=*&action=read"]}
    ]});
    let mut change = write("group.opensocial.access", "self", &grants);
    change.action = OpAction::Update;
    f.admin(vec![change]).await;
    assert_eq!(f.post(NSID, list(), GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, list(), PLAYER).await["entries"], json!([entry]));
    assert_eq!(
        f.post(OPEN_MEMBERS, private_input("no-roles"), GM).await.0,
        StatusCode::OK
    );
    assert_eq!(f.post(OPEN_MEMBERS, open, GM).await.0, StatusCode::FORBIDDEN);
    // The GM can still open, but the member role alone cannot add another
    // player who can no longer read the roster.
    let mut blocked = private_input("lost-roster");
    blocked["cast"] = json!([MEMBER]);
    assert_eq!(f.post(OPEN_MEMBERS, blocked, GM).await.0, StatusCode::CONFLICT);
}

/// A cached cast choice must not admit a departed author or report that the
/// opener lost permission. Rechecking an old receipt could strand its scene.
#[tokio::test]
async fn departure_hides_the_sheet_and_invalidates_only_new_assignments() {
    let f = members_play().await;
    let joined = join(&f, "first").await;
    let entry = create(&f, STRANGER, "Tern").await;
    let retired = create(&f, STRANGER, "Sparrow").await;
    let mut open = private_input("first-scene");
    open["cast"] = json!([STRANGER]);
    open["memberCharacters"] = json!([{"id":entry["id"],"revision":entry["revision"]}]);
    let (status, scene) = f.post(OPEN_MEMBERS, open.clone(), GM).await;
    assert_eq!(status, StatusCode::OK, "{scene}");

    let leave = memberships::respond(&joined["revision"], "leave");
    assert_eq!(f.post(MEMBERSHIP, leave, STRANGER).await.0, StatusCode::OK);
    assert_eq!(call(&f, list(), MEMBER).await["entries"], json!([]));
    let get = json!({"world":WORLD,"action":"get","id":entry["id"]});
    assert_eq!(f.post(NSID, get.clone(), OWNER).await.0, StatusCode::NOT_FOUND);
    let delete = json!({"world":WORLD,"action":"delete","op":"retire","id":retired["id"],
        "revision":retired["revision"]});
    assert_eq!(f.post(NSID, delete.clone(), MEMBER).await.0, StatusCode::NOT_FOUND);
    call(&f, delete, OWNER).await;
    assert_eq!(f.post(OPEN_MEMBERS, open.clone(), GM).await, (status, scene));

    open["op"] = "second-scene".into();
    assert_eq!(
        f.post(OPEN_MEMBERS, open.clone(), STRANGER).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, refusal) = f.post(OPEN_MEMBERS, open.clone(), GM).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refusal}");
    assert_eq!(refusal["error"], "Conflict");

    join(&f, "rejoin").await;
    assert_eq!(call(&f, list(), MEMBER).await["entries"], json!([entry]));
    assert_eq!(call(&f, get, MEMBER).await["entries"][0], entry);
    assert_eq!(f.post(OPEN_MEMBERS, open, GM).await.0, StatusCode::OK);
}

/// If the cursor follows only visible cards, a page of removed players can
/// hide everyone after it or send members back to the same page.
#[tokio::test]
async fn members_can_page_past_a_full_page_of_hidden_cards() {
    let f = members_play().await;
    let joined = join(&f, "invite").await;
    let router = f.router();
    for i in 0..100 {
        let body = json!({"world":WORLD,"action":"create","op":format!("card-{i}"),"name":"Guest"});
        let (status, reply) = Fixture::send(router.clone(), NSID, body, &f.token(STRANGER, WORLD, NSID)).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
    }
    let last = create(&f, PLAYER, "Keeper").await;
    let mut remove = memberships::respond(&joined["revision"], "remove");
    remove["member"] = STRANGER.into();
    assert_eq!(f.post(MEMBERSHIP, remove, OWNER).await.0, StatusCode::OK);

    let first = call(&f, list(), MEMBER).await;
    assert_eq!(first["entries"], json!([]));
    let mut next = list();
    next["cursor"] = first["cursor"].clone();
    let page = call(&f, next, MEMBER).await;
    assert_eq!(page["entries"], json!([last]));
    assert!(page.get("cursor").is_none());
}

/// A plaintext index or receipt could leak a character even when the main
/// sheet is sealed. A second create after restart could duplicate the card.
#[tokio::test]
async fn private_cards_survive_replay_without_plaintext_or_public_events() {
    let mut f = members_play().await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let name = "Ari-of-the-Lanterns";
    let secret = "Owes the ferryman one silver coin";
    let mut upload = jpeg(17, 23);
    upload.splice(2..2, [0xff, 0xfe, 0, 6, b'h', b'o', b'm', b'e']);
    let body = json!({"world":WORLD,"action":"create","op":name,"name":name,"sheet":{"motive":secret},"summary":secret,
        "portrait":{"jpeg":STANDARD.encode(&upload),"alt":"The keeper at dusk"}});
    let saved = call(&f, body.clone(), PLAYER).await;
    let entry = &saved["entries"][0];
    let portrait = &entry["portrait"];
    assert_eq!(portrait["alt"], "The keeper at dusk");
    let encoded = portrait["jpeg"].as_str().unwrap();
    let clean = STANDARD.decode(encoded).unwrap();
    assert!(!clean.windows(4).any(|part| part == b"home"));
    let view = image::load_from_memory(&clean).unwrap();
    assert_eq!((view.width(), view.height()), (17, 23));
    for pair in f.handle().reader().scan(b"", None, usize::MAX).await.unwrap() {
        for bytes in <[_; 2]>::from(pair) {
            for private in [name, secret, encoded, "The keeper at dusk"] {
                assert!(!bytes.windows(private.len()).any(|part| part == private.as_bytes()));
            }
        }
    }
    f.reopen().await;
    assert_eq!(call(&f, body.clone(), PLAYER).await, saved);
    // Different source bytes are not an exact retry even when the pixels match.
    let mut changed = body.clone();
    changed["portrait"]["jpeg"] = STANDARD.encode(jpeg(17, 23)).into();
    assert_eq!(f.post(NSID, changed, PLAYER).await.0, StatusCode::CONFLICT);
    let mut changed = body;
    changed["summary"] = "Changed".into();
    assert_eq!(f.post(NSID, changed, PLAYER).await.0, StatusCode::CONFLICT);
    let page = call(&f, list(), MEMBER).await;
    assert_eq!(
        page["entries"],
        json!([{"id":entry["id"],"revision":entry["revision"],"author":PLAYER,"name":name}])
    );
    let get = json!({"world":WORLD,"action":"get","id":entry["id"]});
    let read = call(&f, get, MEMBER).await;
    assert_eq!(read["entries"][0]["summary"], secret);
    assert_eq!(read["entries"][0]["portrait"], *portrait);
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
}

/// An older editor must not erase a portrait. Retrying an earlier save after
/// explicit removal must not return the removed image or hide the later edit.
#[tokio::test]
async fn only_an_explicit_author_edit_can_remove_a_portrait() {
    let f = members_play().await;
    let joined = join(&f, "sit").await;
    let entry = create(&f, STRANGER, "Tern").await;
    let upload = json!({"world":WORLD,"action":"update","op":"draw","id":entry["id"],
        "revision":entry["revision"],"name":"Tern","portrait":{"jpeg":STANDARD.encode(jpeg(8, 8)),"alt":"Tern by the jetty"}});
    assert_eq!(f.post(NSID, upload.clone(), OWNER).await.0, StatusCode::FORBIDDEN);
    let painted = call(&f, upload.clone(), STRANGER).await;
    let portrait = &painted["entries"][0]["portrait"];
    assert_eq!(portrait["alt"], "Tern by the jetty");
    let rename = json!({"world":WORLD,"action":"update","op":"rename","id":entry["id"],
        "revision":painted["entries"][0]["revision"],"name":"Gull"});
    let renamed = call(&f, rename, STRANGER).await;
    assert_eq!(renamed["entries"][0]["portrait"], *portrait);
    let get = json!({"world":WORLD,"action":"get","id":entry["id"]});
    let leave = memberships::respond(&joined["revision"], "leave");
    assert_eq!(f.post(MEMBERSHIP, leave, STRANGER).await.0, StatusCode::OK);
    assert_eq!(f.post(NSID, get.clone(), OWNER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.post(NSID, upload.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    join(&f, "return").await;
    assert_eq!(call(&f, get.clone(), MEMBER).await["entries"][0]["portrait"], *portrait);
    let remove = json!({"world":WORLD,"action":"update","op":"erase","id":entry["id"],
        "revision":renamed["entries"][0]["revision"],"name":"Gull","removePortrait":true});
    let removed = call(&f, remove, STRANGER).await;
    assert!(removed["entries"][0].get("portrait").is_none());
    let replay = call(&f, upload, STRANGER).await;
    assert_eq!(replay["superseded"], true);
    assert_eq!(replay["entries"], removed["entries"]);
    assert_eq!(call(&f, get, MEMBER).await["entries"], removed["entries"]);
}

/// Checking only the encoded size would admit oversized frames or arbitrary
/// attachments. Reject ambiguous edits without consuming the sheet revision.
#[tokio::test]
async fn invalid_portraits_leave_the_current_revision_usable() {
    let f = members_play().await;
    let entry = create(&f, PLAYER, "Kite").await;
    let edit = json!({"world":WORLD,"action":"update","op":"draw","id":entry["id"],
        "revision":entry["revision"],"name":"Kite"});
    let encoded = STANDARD.encode(jpeg(512, 8));
    let good = json!({"jpeg":encoded,"alt":"é".repeat(240)});
    let mut oversized = jpeg(1, 1);
    oversized.resize(95_999, 0);
    oversized.extend_from_slice(&[0xff, 0xd9]);
    for portrait in [
        Value::Null,
        json!({"jpeg":encoded,"alt":" "}),
        json!({"jpeg":encoded,"alt":"é".repeat(241)}),
        json!({"jpeg":encoded,"alt":"Kite","url":"https://elsewhere.invalid"}),
        json!({"jpeg":format!("{encoded}="),"alt":"Kite"}),
        json!({"jpeg":STANDARD.encode(b"\xff\xd8<html>\xff\xd9"),"alt":"Kite"}),
        json!({"jpeg":STANDARD.encode(oversized),"alt":"Kite"}),
        json!({"jpeg":STANDARD.encode(jpeg(513, 1)),"alt":"Kite"}),
        json!({"jpeg":STANDARD.encode(jpeg(1, 513)),"alt":"Kite"}),
    ] {
        let mut bad = edit.clone();
        bad["portrait"] = portrait;
        assert_eq!(f.post(NSID, bad, PLAYER).await.0, StatusCode::BAD_REQUEST);
    }
    let mut both = edit.clone();
    both["portrait"] = good.clone();
    both["removePortrait"] = true.into();
    assert_eq!(f.post(NSID, both, PLAYER).await.0, StatusCode::BAD_REQUEST);
    let mut save = edit;
    save["portrait"] = good.clone();
    assert_eq!(
        call(&f, save, PLAYER).await["entries"][0]["portrait"]["alt"],
        good["alt"]
    );
}

/// Replacing a character must not let an old tab or a stale cast selection
/// target the new version. Owner removal must not grant editing rights.
#[tokio::test]
async fn only_the_author_can_edit_and_even_the_owner_must_delete_the_reviewed_version() {
    let f = members_play().await;
    let entry = create(&f, PLAYER, "Tern").await;
    let edit = json!({"world":WORLD,"action":"update","op":"edit","id":entry["id"],
        "revision":entry["revision"],"name":"New Tern"});
    assert_eq!(f.post(NSID, edit.clone(), OWNER).await.0, StatusCode::FORBIDDEN);
    let edited = call(&f, edit.clone(), PLAYER).await;
    let mut open = private_input("choose");
    open["memberCharacters"] = json!([{"id":entry["id"],"revision":entry["revision"]}]);
    assert_eq!(f.post(OPEN_MEMBERS, open.clone(), GM).await.0, StatusCode::CONFLICT);
    let mut delete =
        json!({"world":WORLD,"action":"delete","op":"remove","id":entry["id"],"revision":entry["revision"]});
    assert_eq!(f.post(NSID, delete.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let new_rev = &edited["entries"][0]["revision"];
    delete["revision"] = new_rev.clone();
    open["memberCharacters"][0]["revision"] = new_rev.clone();
    assert_eq!(f.post(OPEN_MEMBERS, open.clone(), GM).await.0, StatusCode::OK);
    assert_eq!(f.post(NSID, delete.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let archived = management::archive(&f).await;
    assert_eq!(f.post(NSID, delete.clone(), OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, list(), MEMBER).await["archived"], true);
    management::reopen(&f, &archived).await;
    call(&f, delete.clone(), OWNER).await;
    call(&f, delete, OWNER).await;
    open["op"] = "stale".into();
    assert_eq!(f.post(OPEN_MEMBERS, open, GM).await.0, StatusCode::CONFLICT);
    assert_eq!(f.post(NSID, edit, PLAYER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&f, list(), MEMBER).await["entries"], json!([]));
}

async fn set_fields(f: &Fixture, fields: Value, op: &str) {
    let (_, current) = f.post(MANAGE, json!({"world":WORLD,"action":"get"}), OWNER).await;
    let body = json!({"world":WORLD,"action":"save","op":op,"revision":current.get("revision").expect("settings revision"),
        "details":{"joinPolicy":"invite","displayName":"Watch","config":{"sheetFields":fields}}});
    let (status, response) = f.post(MANAGE, body, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{response}");
}

/// Comparing only against today's form could erase a required answer on
/// creation or make an older character impossible to edit after a redesign.
#[tokio::test]
async fn new_cards_use_the_live_template_and_edits_keep_the_original() {
    let f = members_play().await;
    let fields = json!([{"id":"rank","label":"Rank","kind":"number","required":true}]);
    set_fields(&f, fields.clone(), "number").await;
    assert_eq!(call(&f, list(), PLAYER).await["sheetFields"], fields);
    let mut create = json!({"world":WORLD,"action":"create","op":"ranked","name":"Crow"});
    assert_eq!(f.post(NSID, create.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    create["sheet"] = json!({"fields":fields,"answers":[]});
    assert_eq!(f.post(NSID, create.clone(), PLAYER).await.0, StatusCode::BAD_REQUEST);
    create["sheet"]["answers"] = json!([{"id":"rank","value":["1"]}]);
    let result = call(&f, create.clone(), PLAYER).await;
    let entry = &result["entries"][0];
    set_fields(&f, json!([]), "empty").await;
    let mut edit = json!({"world":WORLD,"action":"update","op":"rename","name":"Rook","id":entry["id"],
        "revision":entry["revision"],"sheet":{"fields":[],"answers":[]}});
    assert_eq!(f.post(NSID, edit.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    edit["sheet"] = create["sheet"].take();
    let changed = call(&f, edit, PLAYER).await;
    assert_eq!(changed["sheetFields"], json!([]));
    assert_eq!(changed["entries"][0]["sheet"], entry["sheet"]);
}
