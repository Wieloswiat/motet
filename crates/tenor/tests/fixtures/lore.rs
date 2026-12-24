use atproto_space::space_repo::OpAction;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use motet_lexicons::at_motet_pilot_play_away::NSID as AWAY;
use motet_rules::Did;
use motet_tenor::{spaces, store::keys};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::management::{archive, reopen};
use super::{Fixture, GM, OWNER, PLAYER, STRANGER, WORLD, WRITE_MEMBERSHIP, away, membership, response, write};

const EDIT: &str = "at.motet.pilot.play.editLore";
const PAGE: &str = "at.motet.pilot.page";

fn create(op: &str, title: &str) -> Value {
    json!({"world":WORLD, "action":"create", "op":op,
        "content":{"title":title,"body":"","links":[],"info":[]}})
}

fn change(op: &str, prior: &Value, action: &str) -> Value {
    json!({"world":WORLD,"action":action,"op":op,"page":prior["page"],"swapRecord":prior["cid"]})
}

async fn owner(f: &Fixture, body: Value) -> Value {
    let (status, reply) = f.post(EDIT, body, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

async fn published(f: &Fixture, page: &Value) -> (StatusCode, Value) {
    let key = page.get("page").and_then(Value::as_str).expect("page key");
    let path = format!("/xrpc/com.atproto.repo.getRecord?repo={WORLD}&collection={PAGE}&rkey={key}");
    let request = Request::get(path).body(Body::empty()).expect("Lore request");
    response(f.router().oneshot(request).await.expect("Lore response")).await
}

/// A lost response must not add another page, audit or revision. Restoring
/// old content must not let a stale editor overwrite the restored revision.
#[tokio::test]
async fn restore_needs_the_current_version_even_after_a_replayed_create() {
    let mut f = Fixture::public().await;
    let draft = create("first", "The keep");
    let page = owner(&f, draft.clone()).await;
    let mut save = change("second", &page, "save");
    save["content"] = json!({"title":"Archive", "body":"The books", "links":[],
        "info":[{"label":"Custodian","value":"Keeper"}]});
    let edited = owner(&f, save.clone()).await;
    f.reopen().await;
    assert_eq!(owner(&f, draft.clone()).await, page);
    assert_eq!(owner(&f, save.clone()).await, edited);
    let (status, record) = published(&f, &page).await;
    assert_eq!(status, StatusCode::OK, "{record}");
    assert_eq!(record["cid"], edited["cid"]);
    assert_eq!(record["value"]["content"], save["content"]);
    let mut restore = change("restore", &edited, "save");
    restore["content"] = draft["content"].clone();
    let restored = owner(&f, restore).await;
    assert_ne!(page["cid"], restored["cid"]);
    save["op"] = "late".into();
    for conflict in [save, create("first", "An impostor")] {
        assert_eq!(f.post(EDIT, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(published(&f, &page).await.1["value"]["content"], draft["content"]);
    let audit = f.audit().await;
    assert_eq!(audit.len(), 3);
    assert!(
        audit
            .iter()
            .all(|row| row["actor"] == OWNER && row["action"] == EDIT && row["subject"] == record["uri"])
    );
}

/// A parent change checked against only the immediate child allows cycles.
/// Deleting a linked page or bypassing the typed API would strand readers.
#[tokio::test]
async fn moves_and_removals_preserve_a_connected_path_for_every_reference() {
    let f = Fixture::public().await;
    let first = owner(&f, create("root", "Places")).await;
    let mut add = create("child", "The keep");
    add["content"]["parent"] = first["page"].clone();
    let child = owner(&f, add.clone()).await;
    let mut nested = create("leaf", "Cellar");
    nested["content"]["parent"] = child["page"].clone();
    let leaf = owner(&f, nested).await;
    let mut cycle = change("cycle", &first, "save");
    cycle["content"] = add["content"].clone();
    cycle["content"]["parent"] = leaf["page"].clone();
    let delete = change("delete", &first, "delete");
    for conflict in [cycle, delete.clone()] {
        assert_eq!(f.post(EDIT, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    let raw = json!({"repo":WORLD,"collection":PAGE,"rkey":first["page"]});
    assert_eq!(
        f.post("com.atproto.repo.deleteRecord", raw, OWNER).await.0,
        StatusCode::FORBIDDEN
    );
    let mut moved = change("move", &child, "save");
    moved["content"] = json!({"title":"Tower","body":"New location", "info":[], "links":[first["page"]]});
    let latest = owner(&f, moved).await;
    assert_eq!(f.post(EDIT, delete.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let mut unlink = change("unlink", &latest, "save");
    unlink["content"] = json!({"title":"Tower","body":"New location","info":[],"links":[]});
    owner(&f, unlink).await;
    owner(&f, delete).await;
    assert!(!published(&f, &first).await.0.is_success());
    add["op"] = "orphan".into();
    assert_eq!(f.post(EDIT, add, OWNER).await.0, StatusCode::CONFLICT);
}

/// A capability check cannot supply a second mutation token. An old GM's
/// receipt must not grant access after removal, even with an unspent token.
#[tokio::test]
async fn permissions_are_current_for_edits_and_retries() {
    let f = Fixture::public().await;
    let request = create("gm", "Chronicle");
    assert_eq!(f.post(EDIT, request.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    let mut private = request.clone();
    private["content"]["audience"] = "members".into();
    assert_eq!(f.post(EDIT, private, OWNER).await.0, StatusCode::BAD_REQUEST);
    let used = f.token(GM, WORLD, EDIT);
    let check = json!({"world":WORLD,"action":"status"});
    let (status, result) = f.post_token(EDIT, check, &used).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        f.post_token(EDIT, request.clone(), &used).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(EDIT, request.clone(), GM).await.0, StatusCode::OK);
    let token = f.token(GM, WORLD, EDIT);
    let mut revoke = write("group.opensocial.membership", GM, &membership(GM, &["player"]));
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;
    assert_eq!(f.post_token(EDIT, request, &token).await.0, StatusCode::FORBIDDEN);
    // Restoring the role alone is insufficient. Neither grant implies the other.
    let mut restore = write("group.opensocial.membership", GM, &membership(GM, &["gm"]));
    restore.action = OpAction::Update;
    f.admin(vec![restore]).await;
    for scope in [format!("repo:{PAGE}"), format!("rpc:{EDIT}")] {
        let rules = json!({"grants":[{"role":"gm","assignable":[],"scopes":[scope]}]});
        let mut grant = write("group.opensocial.permissions", "self", &rules);
        grant.action = OpAction::Update;
        f.admin(vec![grant]).await;
        assert_eq!(
            f.post(EDIT, create("gm", "Chronicle"), GM).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let audit = f.audit().await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["actor"], GM);
}

/// A blanket write ban strands the player's note and loses successful
/// replies. A stale page token must not authorize another edit either.
#[tokio::test]
async fn archive_keeps_lore_receipts_and_allows_away_withdrawal_only() {
    let f = Fixture::public().await;
    let draft = create("first", "The keep");
    let page = owner(&f, draft.clone()).await;
    let check = json!({"world":WORLD,"action":"status"});
    let empty = f.post(AWAY, check.clone(), PLAYER).await.1;
    let set = json!({"world":WORLD,"action":"set","op":"trip","revision":empty["revision"],"note":"Back next week"});
    assert_eq!(f.post(AWAY, set.clone(), PLAYER).await.0, StatusCode::OK);
    let token = f.token(OWNER, WORLD, EDIT);
    let archived = archive(&f).await;
    assert_eq!(owner(&f, check.clone()).await["canEdit"], false);
    assert_eq!(owner(&f, draft).await, page);
    let delete = change("delete", &page, "delete");
    assert_eq!(f.post_token(EDIT, delete.clone(), &token).await.0, StatusCode::CONFLICT);
    assert_eq!(published(&f, &page).await.1["cid"], page["cid"]);

    assert_eq!(f.post(AWAY, check.clone(), PLAYER).await.1["own"]["note"], set["note"]);
    let cleared = away::change(&f, PLAYER, "clear", "return").await;
    assert!(cleared.get("own").is_none());
    let (status, retry) = f.post(AWAY, set, PLAYER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(retry, cleared);
    let fresh = json!({"world":WORLD,"action":"set","op":"again","revision":cleared["revision"]});
    assert_eq!(f.post(AWAY, fresh.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    reopen(&f, &archived).await;
    assert_eq!(owner(&f, check).await["canEdit"], true);
    owner(&f, delete).await;
    assert_eq!(f.post(AWAY, fresh, PLAYER).await.0, StatusCode::OK);
}

/// The owner's wildcard grants must not bypass archive through a different
/// protocol. A forbidden grant in a batch must leave a removal unapplied.
#[tokio::test]
async fn archived_world_rejects_generic_writes_but_can_remove_a_gm() {
    let f = Fixture::public().await;
    let create_space = "group.opensocial.createSpace";
    let room =
        |skey: &str| json!({"type":"at.motet.pilot.space.scene","skey":skey,"access":{"public":false,"grants":[]}});
    let (status, created) = f.post(create_space, room("old"), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let archived = archive(&f).await;
    let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS)
        .expect("members Space")
        .to_string();
    let batch = json!({"space":members,"repo":WORLD,"writes":[
        {"$type":"com.atproto.space.applyWrites#delete","collection":WRITE_MEMBERSHIP,"rkey":GM},
        {"$type":"com.atproto.space.applyWrites#create","collection":WRITE_MEMBERSHIP,"rkey":STRANGER,
            "value":membership(STRANGER,&["gm"])}
    ]});
    let remove = |did: &str| json!({"repo":WORLD,"space":members,"collection":WRITE_MEMBERSHIP,"rkey":did});
    let delete_record = "com.atproto.space.deleteRecord";
    for (method, body) in [
        ("com.atproto.space.applyWrites", batch),
        (delete_record, remove(OWNER)),
        ("com.atproto.space.deleteSpace", json!({"space":created["space"]})),
    ] {
        let (status, result) = f.post(method, body, OWNER).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method}: {result}");
    }
    let check = json!({"world":WORLD,"action":"status"});
    assert_eq!(f.post(EDIT, check.clone(), GM).await.0, StatusCode::OK);
    assert_eq!(f.post(delete_record, remove(GM), OWNER).await.0, StatusCode::OK);
    assert_eq!(f.post(EDIT, check, GM).await.0, StatusCode::FORBIDDEN);

    let profile = "at.motet.pilot.profile";
    let put = json!({"repo":WORLD,"collection":profile,"rkey":"self",
        "record":{"$type":profile,"displayName":"Change","createdAt":"2026-10-26T00:00:00Z"}});
    let requests = [
        ("com.atproto.repo.putRecord", put),
        (create_space, room("new")),
        (
            "com.atproto.space.createRecord",
            json!({"repo":WORLD,"space":members,"collection":WRITE_MEMBERSHIP,
            "rkey":GM,"record":membership(GM,&["gm"])}),
        ),
    ];
    for (method, body) in &requests {
        let (status, result) = f.post(method, body.clone(), OWNER).await;
        assert_eq!(status, StatusCode::CONFLICT, "{method}: {result}");
    }
    reopen(&f, &archived).await;
    for (method, body) in requests {
        let (status, result) = f.post(method, body, OWNER).await;
        assert_eq!(status, StatusCode::OK, "{method}: {result}");
    }
}

/// Public scenes alone do not authorize a public lore tree. A private profile
/// must not leak via a page event, even when the caller owns the World.
#[tokio::test]
async fn private_worlds_cannot_publish_lore() {
    for members_only in [false, true] {
        let f = Fixture::with_scene_policy(members_only).await;
        let events = || f.handle().reader().scan(keys::EVENTS, None, usize::MAX);
        let before = events().await.unwrap();
        let request = create("forbidden", "Secret");
        assert_eq!(f.post(EDIT, request, OWNER).await.0, StatusCode::FORBIDDEN);
        assert_eq!(before, events().await.unwrap());
    }
}
