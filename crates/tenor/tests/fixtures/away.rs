use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use chrono::{SecondsFormat, TimeDelta, Utc};
use motet_lexicons::at_motet_pilot_play_away::NSID;
use motet_lexicons::at_motet_pilot_play_memberaway::NSID as PRIVATE;
use motet_tenor::store::keys;
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, OWNER, PLAYER, STRANGER, WORLD, WRITE_MEMBERSHIP, cutoff, management, membership,
    private_admission::members_play, write,
};

const NOTE: &str = "At the hospital until Saturday";

fn read(action: &str) -> Value {
    json!({"world":WORLD,"action":action})
}

async fn call(f: &Fixture, body: Value, actor: &str) -> Value {
    away(f, NSID, body, actor).await
}

async fn away(f: &Fixture, method: &str, body: Value, actor: &str) -> Value {
    let (status, reply) = f.post(method, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

pub(super) async fn change(f: &Fixture, actor: &str, action: &str, op: &str) -> Value {
    let status = call(f, read("status"), actor).await;
    let revision = status.get("revision").expect("current Away revision");
    let body = json!({"world":WORLD,"action":action,"op":op,"revision":revision});
    call(f, body, actor).await
}

pub(super) async fn assert_sealed(f: &Fixture, fields: &[&str]) {
    for row in f
        .handle()
        .reader()
        .scan(b"", None, usize::MAX)
        .await
        .expect("shard records")
    {
        for bytes in <[_; 2]>::from(row) {
            for private in fields {
                assert!(!bytes.windows(private.len()).any(|part| part == private.as_bytes()));
            }
        }
    }
}

/// A generic roster read, leaked receipt, or plaintext log mutation would
/// disclose a player's absence beyond the audience they chose.
#[tokio::test]
async fn only_current_members_explicitly_requesting_the_list_see_others() {
    let mut f = Fixture::public().await;
    let before = f
        .handle()
        .reader()
        .scan(keys::EVENTS, None, usize::MAX)
        .await
        .expect("public events");
    let token = f.token(PLAYER, WORLD, NSID);
    let (status, empty) = f.post_token(NSID, read("status"), &token).await;
    assert_eq!(status, StatusCode::OK);
    let until = (Utc::now() + TimeDelta::days(7)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let set = json!({"world":WORLD,"action":"set","op":"trip","revision":empty["revision"],"note":NOTE,"until":until});
    assert_eq!(f.post_token(NSID, set.clone(), &token).await.0, StatusCode::FORBIDDEN);
    let saved = call(&f, set.clone(), PLAYER).await;
    let entry = json!({"did":PLAYER,"note":NOTE,"until":until});
    assert!(saved.get("actor").is_none());
    assert_eq!(saved["own"], entry);
    assert!(saved.get("entries").is_none());
    assert_sealed(&f, &[NOTE, &until]).await;
    assert_eq!(f.audit().await.len(), 0);
    assert_eq!(
        f.handle()
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("public events"),
        before
    );
    f.reopen().await;
    assert_eq!(call(&f, read("status"), PLAYER).await, saved);
    let other = call(&f, read("status"), OWNER).await;
    assert!(other.get("entries").is_none() && other.get("own").is_none());
    assert_eq!(call(&f, read("list"), MEMBER).await["entries"], json!([entry]));
    let mine = call(&f, read("list"), PLAYER).await;
    assert_eq!(mine["entries"], json!([mine["own"]]));
    let wrong = f.token(MEMBER, STRANGER, NSID);
    assert_eq!(f.post_token(NSID, read("list"), &wrong).await.0, StatusCode::FORBIDDEN);
    let (status, denial) = f.post(NSID, read("list"), STRANGER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!denial.to_string().contains(NOTE));
    cutoff::owner_start(&f, "freeze").await;
    assert_eq!(f.post(NSID, read("list"), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, set, PLAYER).await.0, StatusCode::FORBIDDEN);
    let private = Fixture::with_scene_policy(true).await;
    assert_eq!(private.post(NSID, read("list"), OWNER).await.0, StatusCode::FORBIDDEN);
}

/// A shared implementation must not accept a public token in private play,
/// return notes on status, or leak private text in receipts or public reads.
#[tokio::test]
async fn members_only_away_uses_its_own_audience_and_single_use_token() {
    let mut public = Fixture::public().await;
    public.members_play = true;
    assert_eq!(public.post(PRIVATE, read("list"), OWNER).await.0, StatusCode::FORBIDDEN);
    let f = members_play().await;
    let token = f.token(PLAYER, WORLD, PRIVATE);
    let (status, empty) = f.post_token(PRIVATE, read("status"), &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty["actor"], PLAYER);
    let op = "private-family-visit";
    let set = json!({"world":WORLD,"action":"set","op":op,"revision":empty["revision"],"note":NOTE});
    assert_eq!(
        f.post_token(PRIVATE, set.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    let public_token = f.token(PLAYER, WORLD, NSID);
    assert_eq!(
        f.post_token(PRIVATE, set.clone(), &public_token).await.0,
        StatusCode::UNAUTHORIZED
    );
    let saved = away(&f, PRIVATE, set.clone(), PLAYER).await;
    assert_sealed(&f, &[NOTE, op]).await;
    assert_eq!(saved["own"], json!({"did":PLAYER,"note":NOTE}));
    assert_eq!(f.post(NSID, set, PLAYER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, read("list"), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(PRIVATE, read("list"), STRANGER).await.0, StatusCode::FORBIDDEN);
    let other = away(&f, PRIVATE, read("status"), MEMBER).await;
    assert!(other.get("entries").is_none() && other.get("own").is_none());
    let list = away(&f, PRIVATE, read("list"), MEMBER).await;
    assert_eq!(list["actor"], MEMBER);
    assert_eq!(list["entries"], json!([saved["own"]]));
}

/// A role can still exist after the roster read grant is revoked. Neither
/// the member nor a reader with an old receipt should recover the note.
#[tokio::test]
async fn private_away_checks_both_reader_and_author_access_on_every_request() {
    let f = members_play().await;
    let status = away(&f, PRIVATE, read("status"), GM).await;
    let set = json!({"world":WORLD,"action":"set","revision":status["revision"],"op":"trip","note":NOTE});
    let saved = away(&f, PRIVATE, set.clone(), GM).await;
    assert_eq!(
        away(&f, PRIVATE, read("list"), PLAYER).await["entries"],
        json!([saved["own"]])
    );
    let token = f.token(GM, WORLD, PRIVATE);
    let grants = json!({"public":false,"grants":[
        {"role":"player","scopes":["space:group.opensocial.members?skey=self&collection=*&action=read"]}
    ]});
    let mut change = write("group.opensocial.access", "self", &grants);
    change.action = OpAction::Update;
    f.admin(vec![change]).await;
    assert_eq!(
        f.post_token(PRIVATE, read("list"), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(PRIVATE, set, GM).await.0, StatusCode::FORBIDDEN);
    assert_eq!(away(&f, PRIVATE, read("list"), PLAYER).await["entries"], json!([]));
}

/// An old tab cannot change an archived note or restore a withdrawn one by
/// retrying a successful share. The author can still take it down.
#[tokio::test]
async fn a_private_archive_allows_withdrawal_but_never_a_stale_edit() {
    let mut f = members_play().await;
    let status = away(&f, PRIVATE, read("status"), MEMBER).await;
    let set = json!({"world":WORLD,"action":"set","revision":status["revision"],"op":"trip","note":NOTE});
    let saved = away(&f, PRIVATE, set.clone(), MEMBER).await;
    let mut changed = set.clone();
    changed["note"] = "Different plans".into();
    assert_eq!(f.post(PRIVATE, changed, MEMBER).await.0, StatusCode::CONFLICT);
    management::archive(&f).await;
    let edit = json!({"world":WORLD,"action":"set","revision":saved["revision"],"op":"edit"});
    assert_eq!(f.post(PRIVATE, edit, MEMBER).await.0, StatusCode::CONFLICT);
    let clear = json!({"world":WORLD,"action":"clear","revision":saved["revision"],"op":"back"});
    let cleared = away(&f, PRIVATE, clear, MEMBER).await;
    assert!(cleared.get("own").is_none());
    f.reopen().await;
    assert_eq!(away(&f, PRIVATE, set, MEMBER).await, cleared);
    assert_eq!(away(&f, PRIVATE, read("list"), PLAYER).await["entries"], json!([]));
}

/// Retrying a set must not undo a later clear. Checking only the current
/// value would also permit a stale set after the status returns to empty.
#[tokio::test]
async fn a_retry_reads_current_status_without_reapplying_the_change() {
    let mut f = Fixture::public().await;
    let empty = call(&f, read("status"), MEMBER).await;
    let set = json!({"world":WORLD,"action":"set","revision":empty["revision"],"op":"away","note":NOTE});
    let saved = call(&f, set.clone(), MEMBER).await;
    assert_eq!(saved["own"], json!({"did":MEMBER,"note":NOTE}));
    let mut changed = set.clone();
    changed["note"] = "New plans".into();
    assert_eq!(f.post(NSID, changed, MEMBER).await.0, StatusCode::CONFLICT);
    let cleared = change(&f, MEMBER, "clear", "back").await;
    assert!(cleared.get("own").is_none());
    f.reopen().await;
    assert_eq!(call(&f, set.clone(), MEMBER).await, cleared);
    let mut stale = set;
    stale["op"] = "stale".into();
    assert_eq!(f.post(NSID, stale, MEMBER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, read("list"), GM).await["entries"], json!([]));
}

/// Identical membership bytes must not carry consent or let an old tab
/// resubmit a note. Exercise the Space write path, not just voluntary leave.
#[tokio::test]
async fn removal_and_same_record_rejoin_cannot_restore_an_absence() {
    let mut f = Fixture::public().await;
    let empty = call(&f, read("status"), MEMBER).await;
    let set = json!({"world":WORLD,"action":"set","revision":empty["revision"],"op":"trip","note":NOTE});
    let saved = call(&f, set.clone(), MEMBER).await;
    let token = f.token(MEMBER, WORLD, NSID);
    let grant = write(WRITE_MEMBERSHIP, MEMBER, &membership(MEMBER, &["member"]));
    let mut removal = grant.clone();
    removal.action = OpAction::Delete;
    removal.value = None;
    f.admin(vec![removal]).await;
    assert_eq!(f.post_token(NSID, read("list"), &token).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, set.clone(), MEMBER).await.0, StatusCode::FORBIDDEN);
    f.admin(vec![grant.clone()]).await;
    f.reopen().await;
    assert_eq!(call(&f, read("list"), OWNER).await["entries"], json!([]));
    let retry = call(&f, set, MEMBER).await;
    assert!(retry.get("own").is_none());
    let stale = json!({"world":WORLD,"action":"set","revision":saved["revision"],"op":"edit","note":NOTE});
    assert_eq!(f.post(NSID, stale, MEMBER).await.0, StatusCode::CONFLICT);
    let mut replace = grant;
    replace.action = OpAction::Update;
    f.admin(vec![replace]).await;
    let stale = json!({"world":WORLD,"action":"set","revision":retry["revision"],"op":"later","note":NOTE});
    assert_eq!(f.post(NSID, stale, MEMBER).await.0, StatusCode::CONFLICT);
}

/// Removing a role does not rewrite membership records. Looking only at
/// the member DID would keep a revoked reader and their note on the list.
#[tokio::test]
async fn a_retired_role_neither_grants_access_nor_keeps_an_entry_visible() {
    let f = Fixture::public().await;
    change(&f, MEMBER, "set", "leave").await;
    let player = change(&f, PLAYER, "set", "leave").await;
    let mut role = write("group.opensocial.role", "member", &json!({"displayName":"Member"}));
    role.action = OpAction::Delete;
    role.value = None;
    f.admin(vec![role]).await;
    assert_eq!(f.post(NSID, read("list"), MEMBER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&f, read("list"), OWNER).await["entries"], json!([player["own"]]));
}

/// Without a list request during retirement, a recreated role could revive
/// an old note or let an old empty form grant consent after a rejoin.
#[tokio::test]
async fn recreating_the_last_role_cannot_restore_an_absence_or_a_pending_edit() {
    let mut f = Fixture::public().await;
    let role = write("group.opensocial.role", "member", &json!({"displayName":"Member"}));
    let mut retire = role.clone();
    retire.action = OpAction::Delete;
    retire.value = None;
    let mut second = write(WRITE_MEMBERSHIP, PLAYER, &membership(PLAYER, &["member", "player"]));
    second.action = OpAction::Update;
    f.admin(vec![
        second,
        write(WRITE_MEMBERSHIP, STRANGER, &membership(STRANGER, &["member"])),
    ])
    .await;
    let pending = call(&f, read("status"), STRANGER).await;
    let empty = call(&f, read("status"), MEMBER).await;
    let set = json!({"world":WORLD,"action":"set","revision":empty["revision"],"op":"trip","note":NOTE});
    let saved = call(&f, set.clone(), MEMBER).await;
    let continuing = change(&f, PLAYER, "set", "leave").await;

    f.admin(vec![retire]).await;
    f.admin(vec![role]).await;
    f.reopen().await;
    assert_eq!(
        call(&f, read("list"), OWNER).await["entries"],
        json!([continuing["own"]])
    );
    assert!(call(&f, set, MEMBER).await.get("own").is_none());
    for (actor, prior) in [(MEMBER, saved), (STRANGER, pending)] {
        let stale = json!({"world":WORLD,"action":"set","revision":prior["revision"],"op":"stale","note":NOTE});
        assert_eq!(f.post(NSID, stale, actor).await.0, StatusCode::CONFLICT);
    }
}

/// Reject overlong and ambiguous changes without losing the last accepted
/// status. Counting Unicode scalars would reject valid combining sequences.
#[tokio::test]
async fn only_the_actor_can_set_a_bounded_note_and_unambiguous_return_time() {
    let f = Fixture::public().await;
    let initial = call(&f, read("status"), PLAYER).await;
    let note = "a\u{301}".repeat(300);
    let request = json!({"world":WORLD,"action":"set","revision":initial["revision"],"op":"trip","note":note});
    let saved = call(&f, request, PLAYER).await;
    assert_eq!(saved["own"]["note"], note);
    let edit = json!({"world":WORLD,"action":"set","revision":saved["revision"],"op":"edit"});
    for (field, value) in [
        ("note", json!("a".repeat(301))),
        ("note", json!("a\u{301}\u{301}".repeat(300))),
        ("until", Value::Null),
        ("until", json!("2001-01-01T00:00:00Z")),
        ("until", json!((Utc::now() + TimeDelta::days(370)).to_rfc3339())),
        ("member", json!(GM)),
        ("action", json!("list")),
    ] {
        let mut bad = edit.clone();
        bad[field] = value;
        assert_eq!(f.post(NSID, bad, PLAYER).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(call(&f, read("status"), PLAYER).await, saved);
}
