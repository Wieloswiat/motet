use atproto_space::space_repo::OpAction;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use motet_tenor::store::keys;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{Fixture, GM, OWNER, PLAYER, WORLD, membership, response, write};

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
