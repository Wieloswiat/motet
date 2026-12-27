use std::sync::atomic::Ordering;

use atproto_record::tid::Tid;
use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_memberlore::{MemberLoreInput, MemberLoreOutput, NSID};
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, OWNER, PLAYER, STRANGER, WORLD, invited, management, memberships,
    private_admission::members_play, write,
};

fn create(op: &str, title: &str, body: &str) -> Value {
    json!({"world":WORLD,"action":"create","op":op,"content":{"title":title,"body":body,"links":[],"info":[]}})
}

fn change(op: &str, page: &Value, action: &str) -> Value {
    json!({"world":WORLD,"action":action,"op":op,"page":page["page"],"revision":page["revision"]})
}

async fn call(f: &Fixture, body: Value, actor: &str) -> Value {
    let request: MemberLoreInput = serde_json::from_value(body.clone()).expect("valid Lore request");
    let (status, reply) = f.post(NSID, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let tree: MemberLoreOutput = serde_json::from_value(reply.clone()).expect("valid Lore response");
    assert!(tree.matches(&request, actor));
    reply
}

/// Knowing a page ID and holding an unused token cannot outlive a seat or a
/// hosted account. A public World cannot opt into this method by naming itself.
#[tokio::test]
async fn only_current_hosted_members_can_open_a_known_page() {
    let mut f = Fixture::with_scene_policy(true).await;
    let draft = create("first", "Hidden stairs", "Under the bridge.");
    assert!(!f.post(NSID, draft.clone(), OWNER).await.0.is_success());
    let active = invited::invited(&mut f).await;
    let saved = call(&f, draft.clone(), OWNER).await;
    let get = json!({"world":WORLD,"action":"get","page":saved["current"]["page"]});
    let (_, offer) = f.post(MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(NSID, get.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let (status, joined) = f.post(MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(status, StatusCode::OK, "{joined}");
    let read = call(&f, get.clone(), STRANGER).await;
    assert_eq!(read["current"], saved["current"]);
    assert_eq!(read["canEdit"], false);
    active.store(false, Ordering::SeqCst);
    assert_eq!(f.post(NSID, get.clone(), STRANGER).await.0, StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    let before = f.token(STRANGER, WORLD, NSID);
    let leave = memberships::respond(&joined["revision"], "leave");
    assert_eq!(f.post(MEMBERSHIP, leave, STRANGER).await.0, StatusCode::OK);
    assert_eq!(f.post_token(NSID, get, &before).await.0, StatusCode::FORBIDDEN);

    let mut public = Fixture::public().await;
    public.members_play = true;
    assert_eq!(public.post(NSID, draft, OWNER).await.0, StatusCode::FORBIDDEN);
}

/// A read token could double as an edit. A GM grant, archive or stale owner
/// receipt must not override today's role and members Space checks.
#[tokio::test]
async fn only_the_current_owner_can_edit_and_even_retries_need_access() {
    let f = members_play().await;
    let draft = create("first", "Clock tower", "");
    let list = json!({"world":WORLD,"action":"list"});
    let token = f.token(OWNER, WORLD, NSID);
    assert_eq!(f.post_token(NSID, list.clone(), &token).await.0, StatusCode::OK);
    assert_eq!(f.post_token(NSID, draft.clone(), &token).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, draft.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let mut ambiguous = draft.clone();
    ambiguous["content"]["audience"] = "public".into();
    assert_eq!(f.post(NSID, ambiguous, OWNER).await.0, StatusCode::BAD_REQUEST);
    let saved = call(&f, draft.clone(), OWNER).await;
    let delete = change("remove", &saved["current"], "delete");
    assert_eq!(f.post(NSID, delete.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    let archived = management::archive(&f).await;
    assert_eq!(call(&f, list.clone(), OWNER).await["canEdit"], false);
    assert_eq!(call(&f, list.clone(), MEMBER).await["archived"], true);
    assert_eq!(f.post(NSID, delete, OWNER).await.0, StatusCode::CONFLICT);
    management::reopen(&f, &archived).await;
    assert_eq!(call(&f, draft.clone(), OWNER).await, saved);
    let grants = json!({"public":false,"grants":[
        {"role":"player","scopes":["space:group.opensocial.members?skey=self&collection=*&action=read"]}
    ]});
    let mut revoke = write("group.opensocial.access", "self", &grants);
    revoke.action = OpAction::Update;
    let grants = json!({"grants":[{"role":"owner","assignable":[],"scopes":["rpc:*"]}]});
    let mut permissions = write("group.opensocial.permissions", "self", &grants);
    permissions.action = OpAction::Update;
    f.admin(vec![permissions, revoke]).await;
    assert_eq!(f.post(NSID, draft, OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, list, PLAYER).await["pages"], saved["pages"]);
}

/// A prior receipt cannot stand in for today's RPC grant. Auditing retries
/// or including the page in the subject would mislead GMs or disclose Lore.
#[tokio::test]
async fn private_lore_edits_require_a_live_grant_and_leave_only_a_world_audit() {
    let f = members_play().await;
    let draft = create("tower", "Hidden tower", "Enter by the stairs.");
    let saved = call(&f, draft.clone(), OWNER).await;
    assert_eq!(call(&f, draft.clone(), OWNER).await, saved);
    let pending = f.token(OWNER, WORLD, NSID);
    let grants = json!({"grants":[{"role":"gm","assignable":[],"scopes":[format!("rpc:{NSID}")]}]});
    let mut revoke = write("group.opensocial.permissions", "self", &grants);
    revoke.action = OpAction::Update;
    f.admin(vec![revoke]).await;

    assert_eq!(f.post_token(NSID, draft, &pending).await.0, StatusCode::FORBIDDEN);
    for actor in [OWNER, GM] {
        let get = json!({"world":WORLD,"action":"get","page":saved["current"]["page"]});
        let read = call(&f, get, actor).await;
        assert_eq!(read["current"], saved["current"]);
        assert_eq!(read["canEdit"], false);
        let remove = change("remove", &saved["current"], "delete");
        assert_eq!(f.post(NSID, remove, actor).await.0, StatusCode::FORBIDDEN);
    }
    let audit = f.audit().await;
    assert_eq!(audit.len(), 1);
    let at = audit[0]["at"].as_str().unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(at).is_ok());
    assert_eq!(
        audit[0],
        json!({
            "$type":"at.motet.pilot.audit", "actor":OWNER, "action":NSID, "subject":format!("at://{WORLD}"), "at":at
        })
    );
}

/// Accidentally using a public record, plaintext index or operation key leaks
/// Lore. A lost create receipt must not duplicate a page after shard replay.
#[tokio::test]
async fn private_pages_and_search_survive_restart_without_plaintext_or_public_events() {
    let mut f = members_play().await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let title = "Lantern-Keepers";
    let prose = "Meet at moonrise";
    let mut draft = create(title, title, prose);
    draft["content"]["info"] = json!([{"label":"Signal", "value":"Blue smoke"}]);
    let saved = call(&f, draft.clone(), OWNER).await;
    for pair in f.handle().reader().scan(b"", None, usize::MAX).await.unwrap() {
        for bytes in <[_; 2]>::from(pair) {
            for private in [title, prose, "Blue smoke"] {
                assert!(!bytes.windows(private.len()).any(|part| part == private.as_bytes()));
            }
        }
    }
    f.reopen().await;
    assert_eq!(call(&f, draft.clone(), OWNER).await, saved);
    draft["content"]["body"] = "Different".into();
    assert_eq!(f.post(NSID, draft, OWNER).await.0, StatusCode::CONFLICT);
    call(&f, create("second", "Market", ""), OWNER).await;
    for q in ["Moonrise", "KEEPERS"] {
        let search = json!({"world":WORLD,"action":"list","q":q});
        let list = call(&f, search, PLAYER).await;
        assert_eq!(list["pages"][0]["matches"], true);
        assert_eq!(list["pages"][1]["matches"], false);
        assert_eq!(list["pages"][1]["stub"], true);
        assert!(!list.to_string().contains(prose));
        let get = json!({"world":WORLD,"action":"get","page":saved["current"]["page"],"q":q});
        assert_eq!(call(&f, get, PLAYER).await["current"], saved["current"]);
    }
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
}

/// A move under a descendant creates a cycle. A stale edit or superseded
/// receipt must not undo the move that made a previous parent safe to remove.
#[tokio::test]
async fn moves_and_removals_preserve_references_and_reject_superseded_revisions() {
    let f = members_play().await;
    let root = call(&f, create("root", "Places", ""), OWNER).await;
    let mut branch = create("branch", "Castle", "Old text");
    branch["content"]["parent"] = root["current"]["page"].clone();
    let created = call(&f, branch.clone(), OWNER).await;
    let child = &created["current"];
    let mut leaf = create("leaf", "Chapel", "");
    leaf["content"]["parent"] = child["page"].clone();
    let nested = call(&f, leaf, OWNER).await;
    let mut cycle = change("cycle", &root["current"], "save");
    cycle["content"] = json!({"title":"Loop","parent":nested["current"]["page"],"links":[],"body":"","info":[]});
    let delete = change("remove", &root["current"], "delete");
    for conflict in [cycle, delete.clone()] {
        assert_eq!(f.post(NSID, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    let mut save = change("move", child, "save");
    save["content"] = json!({"title":"Keep","links":[root["current"]["page"]],"body":"New text","info":[]});
    let moved = call(&f, save.clone(), OWNER).await;
    assert_eq!(call(&f, save.clone(), OWNER).await, moved);
    assert_ne!(moved["current"]["revision"], child["revision"]);
    for conflict in [delete.clone(), branch.clone(), change("stale", child, "delete")] {
        assert_eq!(f.post(NSID, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    let mut unlink = change("unlink", &moved["current"], "save");
    unlink["content"] = save["content"].take();
    unlink["content"]["links"] = json!([]);
    let latest = call(&f, unlink, OWNER).await;
    let removed = call(&f, delete.clone(), OWNER).await;
    assert_eq!(call(&f, delete, OWNER).await, removed);
    branch["op"] = "orphan".into();
    assert_eq!(f.post(NSID, branch, OWNER).await.0, StatusCode::CONFLICT);
    let get = json!({"world":WORLD,"action":"get","page":child["page"]});
    assert_eq!(call(&f, get, PLAYER).await["current"], latest["current"]);
}

/// Mixing replies from another account, World or tab must not release a
/// page body in a tree request or return the wrong version to an editor.
#[tokio::test]
async fn only_the_requested_page_and_revision_can_cross_the_appview_boundary() {
    let f = members_play().await;
    let draft = create("first", "Tower", "Old text");
    let saved = call(&f, draft.clone(), OWNER).await;
    let mut request: MemberLoreInput = serde_json::from_value(draft).unwrap();
    let mut reply: MemberLoreOutput = serde_json::from_value(saved).unwrap();
    assert!(!reply.matches(&request, PLAYER));
    request.world = PLAYER.into();
    assert!(!reply.matches(&request, OWNER));
    request.world = WORLD.into();
    request.content.as_mut().unwrap().body = "Changed".into();
    assert!(!reply.matches(&request, OWNER));
    let list = serde_json::from_value(json!({"action":"list","world":WORLD})).unwrap();
    assert!(!reply.matches(&list, OWNER));
    let id = &reply.pages[0].page;
    let get = serde_json::from_value(json!({"action":"get","world":WORLD,"page":id})).unwrap();
    assert!(reply.matches(&get, OWNER));
    let current = reply.current.as_mut().unwrap();
    current.revision = Tid::next_after(&Tid::decode(&current.revision).unwrap()).encode();
    assert!(!reply.matches(&get, OWNER));
    reply.current = None;
    assert!(reply.matches(&list, OWNER));
    reply.pages[0].extra.insert("body".into(), "Old text".into());
    assert!(!reply.matches(&list, OWNER));
}
