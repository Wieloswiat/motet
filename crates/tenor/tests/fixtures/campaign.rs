use std::sync::atomic::Ordering;

use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_campaign::{CampaignInput, CampaignOutput, NSID};
use motet_lexicons::at_motet_pilot_play_gmroles::NSID as DUTIES;
use motet_tenor::store::keys;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Fixture, GM, MEMBER, OWNER, PLAYER, STRANGER, WORLD, WRITE_MEMBERSHIP, away, cutoff, gm_roles, invited, management,
    membership, private_admission::members_play, turns::succeed, write,
};

fn list(private: bool, audience: &str) -> Value {
    json!({"world":WORLD,"membersOnly":private,"audience":audience,"action":"list"})
}

fn create(private: bool, kind: &str, title: &str) -> Value {
    let audience = if kind == "note" { "gm" } else { "members" };
    let mut body = json!({"world":WORLD,"membersOnly":private,"audience":audience,"action":"create","op":title,
        "content":{"kind":kind,"title":title,"body":"","links":[]}});
    let content = body
        .get_mut("content")
        .and_then(Value::as_object_mut)
        .expect("new campaign item has content");
    if kind == "session" {
        content.insert("startsAt".into(), "2028-02-29T20:30:00+05:30".into());
    } else if kind == "announcement" {
        content.insert("pinned".into(), true.into());
    }
    body
}

fn pinned(private: bool) -> Value {
    json!({"world":WORLD,"membersOnly":private,"audience":"members","action":"pinned"})
}

fn change(entry: &Value, action: &str, op: &str) -> Value {
    json!({"world":WORLD,"membersOnly":false,"audience":"members","action":action,"op":op,
        "id":entry["id"],"revision":entry["revision"]})
}

async fn call(f: &Fixture, body: Value, actor: &str) -> Value {
    let request = CampaignInput::deserialize(&body).expect("valid campaign request");
    let reply = succeed(f, NSID, body, actor).await;
    let page = CampaignOutput::deserialize(&reply).expect("valid campaign response");
    assert!(page.matches(&request, actor));
    reply
}

/// Even the GM Space and the members' page metadata must not reveal a note.
/// A delegated editor with a receipt loses access as soon as duties change.
#[tokio::test]
async fn only_current_lore_editors_can_discover_notes() {
    let mut f = members_play().await;
    let roster = gm_roles::join(&f).await;
    let members = list(true, "members");
    let before = call(&f, members.clone(), PLAYER).await;
    let audit = f.audit().await;
    let note = create(true, "note", "Silent-vault");
    let saved = call(&f, note, OWNER).await;
    assert_eq!(f.audit().await, audit);
    assert_eq!(call(&f, members, PLAYER).await, before);
    let notes = list(true, "gm");
    for actor in [GM, PLAYER, STRANGER] {
        assert_eq!(f.post(NSID, notes.clone(), actor).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(f.post(NSID, list(false, "gm"), OWNER).await.0, StatusCode::FORBIDDEN);
    let mut link = create(true, "location", "Archive");
    link["content"]["links"] = json!([saved["entries"][0]["id"]]);
    assert_eq!(f.post(NSID, link, OWNER).await.0, StatusCode::CONFLICT);
    let grant = gm_roles::set(&roster, "editor", &["lore"]);
    let current = succeed(&f, DUTIES, grant, OWNER).await;
    assert_eq!(call(&f, notes.clone(), STRANGER).await["entries"], saved["entries"]);
    let second = create(true, "note", "Unsuspected-trap");
    call(&f, second.clone(), STRANGER).await;
    let session = create(true, "session", "Gathering");
    assert_eq!(f.post(NSID, session.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let token = f.token(STRANGER, WORLD, NSID);
    let replacement = gm_roles::set(&current, "scheduler", &["scenes"]);
    succeed(&f, DUTIES, replacement, OWNER).await;
    assert_eq!(f.post_token(NSID, notes, &token).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(NSID, second, STRANGER).await.0, StatusCode::FORBIDDEN);
    call(&f, session, STRANGER).await;
    away::assert_sealed(&f, &["Silent-vault", "Unsuspected-trap"]).await;
    let active = invited::invited(&mut f).await;
    call(&f, list(true, "members"), STRANGER).await;
    active.store(false, Ordering::SeqCst);
    assert_eq!(
        f.post(NSID, list(true, "members"), STRANGER).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// A public World need not publish the organizer. A cursor must traverse
/// member entries only, even when notes would push it over a page boundary.
#[tokio::test]
async fn members_page_through_a_public_world_without_publication_or_hidden_counts() {
    let f = Fixture::public().await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let read = list(false, "members");
    let token = f.token(OWNER, WORLD, NSID);
    assert_eq!(f.post_token(NSID, read.clone(), &token).await.0, StatusCode::OK);
    let location = create(false, "location", "Discreet-crossing");
    assert_eq!(
        f.post_token(NSID, location.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    call(&f, location, OWNER).await;
    call(&f, create(false, "note", "Decoy-clue"), OWNER).await;
    for n in 1..12 {
        call(&f, create(false, "journal", &format!("visit-{n}")), MEMBER).await;
    }
    let first = call(&f, read.clone(), PLAYER).await;
    assert!(first.get("cursor").is_none());
    call(&f, create(false, "chapter", "Return"), OWNER).await;
    let next = call(&f, read.clone(), PLAYER).await;
    assert_eq!(first["entries"], next["entries"]);
    let mut more = read.clone();
    more["cursor"] = next["cursor"].clone();
    let last = call(&f, more.clone(), PLAYER).await;
    assert_eq!(last["entries"].as_array().unwrap().len(), 1);
    assert_eq!(last["entries"][0]["content"]["title"], "Return");
    assert_eq!(f.post(NSID, more, STRANGER).await.0, StatusCode::FORBIDDEN);
    away::assert_sealed(&f, &["Discreet-crossing", "Decoy-clue"]).await;
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
    cutoff::owner_start(&f, "close").await;
    assert_eq!(f.post(NSID, read, OWNER).await.0, StatusCode::FORBIDDEN);
}

/// Filtering the first campaign page would miss the newest announcements.
/// Sorting by creation time would bury a correction to an older one.
#[tokio::test]
async fn pins_follow_the_latest_revisions_across_pages_without_publishing_them() {
    let mut f = Fixture::public().await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let initial = call(&f, create(false, "announcement", "New-time"), OWNER).await;
    let first = &initial["entries"][0];
    for n in 1..12 {
        call(&f, create(false, "journal", &format!("day-{n}")), MEMBER).await;
    }
    for title in ["Rendezvous", "Intermission", "Finale"] {
        call(&f, create(false, "announcement", title), OWNER).await;
    }
    f.reopen().await;
    let latest = call(&f, pinned(false), MEMBER).await;
    let entries = &latest["entries"];
    assert_eq!(entries.as_array().unwrap().len(), 3);
    assert_eq!(entries[0]["content"]["title"], "Finale");
    assert_eq!(entries[1]["content"]["title"], "Intermission");
    assert_eq!(entries[2]["content"]["title"], "Rendezvous");
    assert!(latest.get("cursor").is_none());
    assert_eq!(f.post(NSID, pinned(false), STRANGER).await.0, StatusCode::FORBIDDEN);

    let mut correct = change(first, "save", "correct");
    correct["content"] = first["content"].clone();
    correct["content"]["body"] = "Before sundown".into();
    call(&f, correct.clone(), OWNER).await;
    let fresh = call(&f, pinned(false), PLAYER).await;
    let updated = &fresh["entries"][0];
    assert_eq!(updated["content"], correct["content"]);
    assert_eq!(fresh["entries"][1], entries[0]);
    let stale = change(first, "delete", "stale");
    assert_eq!(f.post(NSID, stale, OWNER).await.0, StatusCode::CONFLICT);
    let mut unpin = change(updated, "save", "unpin");
    unpin["content"] = updated["content"].clone();
    unpin["content"]["pinned"] = false.into();
    call(&f, unpin, OWNER).await;
    let replay = call(&f, correct, OWNER).await;
    assert_eq!(replay["entries"][0]["content"]["pinned"], false);
    assert_eq!(call(&f, pinned(false), MEMBER).await, latest);
    away::assert_sealed(&f, &["Before sundown", "Intermission"]).await;
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );

    management::archive(&f).await;
    let remove = change(&entries[0], "delete", "remove");
    assert_eq!(f.post(NSID, remove, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, pinned(false), PLAYER).await["entries"], *entries);
}

/// A Scenes appointment is not a permanent permission to edit. Neither
/// authorship nor a Lore appointment can substitute for the revoked duty.
#[tokio::test]
async fn private_pins_require_membership_to_read_and_current_scenes_duty_to_change() {
    let f = members_play().await;
    let post = create(true, "announcement", "Midnight-gathering");
    let roster = gm_roles::join(&f).await;
    let grant = gm_roles::set(&roster, "grant", &["scenes"]);
    let appointed = succeed(&f, DUTIES, grant, OWNER).await;
    let saved = call(&f, post.clone(), STRANGER).await;
    let entry = &saved["entries"][0];
    assert_eq!(call(&f, pinned(true), PLAYER).await["entries"], saved["entries"]);
    assert_eq!(f.post(NSID, pinned(false), OWNER).await.0, StatusCode::FORBIDDEN);
    let mut link = create(true, "journal", "Hold");
    link["content"]["links"] = json!([entry["id"]]);
    assert_eq!(f.post(NSID, link, PLAYER).await.0, StatusCode::CONFLICT);

    let mut remove = change(entry, "delete", "remove");
    remove["membersOnly"] = true.into();
    let token = f.token(STRANGER, WORLD, NSID);
    let switch = gm_roles::set(&appointed, "switch", &["lore"]);
    succeed(&f, DUTIES, switch, OWNER).await;
    assert_eq!(
        f.post_token(NSID, remove.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(NSID, post, STRANGER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        f.post(NSID, create(true, "announcement", "Extra"), GM).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(call(&f, pinned(true), STRANGER).await["entries"], saved["entries"]);
    let reader = f.token(STRANGER, WORLD, NSID);
    let mut leave = write(WRITE_MEMBERSHIP, STRANGER, &membership(STRANGER, &["member"]));
    leave.action = OpAction::Delete;
    leave.value = None;
    f.admin(vec![leave]).await;
    assert_eq!(f.post_token(NSID, pinned(true), &reader).await.0, StatusCode::FORBIDDEN);
    call(&f, remove, OWNER).await;
    assert_eq!(call(&f, pinned(true), PLAYER).await["entries"], json!([]));
}

/// A departing author must not leave journals that no one can remove.
/// A link through a chapter can still be broken by the owner.
#[tokio::test]
async fn journal_chains_remain_removable_without_rewriting_the_authors_work() {
    let f = Fixture::public().await;
    let first = call(&f, create(false, "journal", "Ford"), PLAYER).await;
    let journal = &first["entries"][0];
    let mut second = create(false, "journal", "Bridge");
    second["content"]["links"] = json!([journal["id"]]);
    let pair = call(&f, second, PLAYER).await;
    let mut third = create(false, "journal", "Harbour");
    third["content"]["links"] = json!([pair["entries"][1]["id"]]);
    let chain = call(&f, third, PLAYER).await;
    let mut edit = change(journal, "save", "backlink");
    edit["content"] = journal["content"].clone();
    for index in [1, 2] {
        edit["content"]["links"] = json!([chain["entries"][index]["id"]]);
        assert_eq!(f.post(NSID, edit.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    }
    let mut chapter = create(false, "chapter", "Arrival");
    chapter["content"]["links"] = json!([journal["id"]]);
    let book = call(&f, chapter, OWNER).await;
    let chapter = &book["entries"][3];
    edit["content"]["links"] = json!([chapter["id"]]);
    call(&f, edit, PLAYER).await;
    super::turns::remove_player(&f).await;
    let mut unlink = change(chapter, "save", "unlink");
    unlink["content"] = chapter["content"].clone();
    unlink["content"]["links"] = json!([]);
    let mut current = call(&f, unlink, OWNER).await;
    for index in (0..3).rev() {
        let remove = change(&current["entries"][index], "delete", &format!("remove-{index}"));
        current = call(&f, remove, OWNER).await;
    }
    assert_eq!(current["entries"].as_array().unwrap().len(), 1);
    assert_eq!(current["entries"][0]["id"], chapter["id"]);
}

/// Two editors racing on one item cannot overwrite each other. An unrelated
/// change must not invalidate another card or allow dangling references.
#[tokio::test]
async fn edits_pin_one_revision_and_preserve_links_across_retries() {
    let mut f = Fixture::public().await;
    let root = call(&f, create(false, "chapter", "Crossing"), OWNER).await;
    let chapter = &root["entries"][0];
    let mut journal = create(false, "journal", "Sightings");
    journal["content"]["links"] = json!([chapter["id"]]);
    let linked = call(&f, journal.clone(), PLAYER).await;
    let remove = change(chapter, "delete", "remove");
    assert_eq!(f.post(NSID, remove.clone(), OWNER).await.0, StatusCode::CONFLICT);
    let mut left = change(chapter, "save", "a");
    left["content"] = chapter["content"].clone();
    left["content"]["body"] = "Left".into();
    let mut right = left.clone();
    right["op"] = "b".into();
    right["content"]["body"] = "Right".into();
    let (a, b) = tokio::join!(f.post(NSID, left, OWNER), f.post(NSID, right, OWNER));
    let (won, lost) = if a.0 == StatusCode::OK { (a, b) } else { (b, a) };
    assert_eq!(won.0, StatusCode::OK);
    assert_eq!(lost.0, StatusCode::CONFLICT);
    let mut unlink = change(&linked["entries"][1], "save", "unlink");
    unlink["content"] = journal["content"].clone();
    unlink["content"]["links"] = json!([]);
    assert_eq!(f.post(NSID, unlink.clone(), OWNER).await.0, StatusCode::FORBIDDEN);
    call(&f, unlink, PLAYER).await;
    assert_eq!(f.post(NSID, remove, OWNER).await.0, StatusCode::CONFLICT);
    let deleted = call(&f, change(&won.1["entries"][0], "delete", "final"), OWNER).await;
    f.reopen().await;
    let live = call(&f, journal.clone(), PLAYER).await;
    assert_eq!(live["entries"], deleted["entries"]);
    assert_eq!(live["entries"][0]["content"]["links"], json!([]));
    journal["content"]["body"] = "Superseded".into();
    assert_eq!(f.post(NSID, journal, PLAYER).await.0, StatusCode::CONFLICT);
}

/// Rejoining with the same DID or restoring an old receipt is not a new
/// answer. Nor does an RSVP transfer to a rescheduled session.
#[tokio::test]
async fn attendance_needs_current_membership_and_an_unchanged_session() {
    let f = Fixture::public().await;
    let opened = call(&f, create(false, "session", "Meeting"), OWNER).await;
    let session = &opened["entries"][0];
    assert_eq!(session["content"]["startsAt"], "2028-02-29T20:30:00+05:30");
    let mut yes = change(session, "rsvp", "going");
    yes["answer"] = "yes".into();
    let saved = call(&f, yes.clone(), MEMBER).await;
    assert_eq!(
        saved["entries"][0]["attendance"],
        json!([{"member":MEMBER,"answer":"yes"}])
    );
    assert_eq!(f.post(NSID, yes.clone(), PLAYER).await.0, StatusCode::CONFLICT);
    let token = f.token(MEMBER, WORLD, NSID);
    let grant = write(WRITE_MEMBERSHIP, MEMBER, &membership(MEMBER, &["member"]));
    let mut remove = grant.clone();
    remove.action = OpAction::Delete;
    remove.value = None;
    f.admin(vec![remove]).await;
    assert_eq!(f.post_token(NSID, yes.clone(), &token).await.0, StatusCode::FORBIDDEN);
    f.admin(vec![grant]).await;
    let replay = call(&f, yes.clone(), MEMBER).await;
    assert_eq!(replay["entries"][0]["attendance"], json!([]));
    yes["op"] = "after".into();
    yes["revision"] = replay["entries"][0]["revision"].clone();
    let signed = call(&f, yes.clone(), MEMBER).await;
    let mut move_time = change(&signed["entries"][0], "save", "later");
    move_time["content"] = session["content"].clone();
    move_time["content"]["startsAt"] = "2028-03-01T20:30:00+05:30".into();
    call(&f, move_time, OWNER).await;
    let later = call(&f, yes.clone(), MEMBER).await;
    assert_eq!(later["entries"][0]["attendance"], json!([]));
    yes["op"] = "fresh".into();
    yes["revision"] = later["entries"][0]["revision"].clone();
    call(&f, yes.clone(), MEMBER).await;
    let role = write("group.opensocial.role", "member", &json!({"displayName":"Member"}));
    let mut retire = role.clone();
    retire.action = OpAction::Delete;
    retire.value = None;
    f.admin(vec![retire]).await;
    f.admin(vec![role]).await;
    let restored = call(&f, yes.clone(), MEMBER).await;
    assert_eq!(restored["entries"][0]["attendance"], json!([]));
    management::archive(&f).await;
    yes["op"] = "after-archive".into();
    yes["revision"] = restored["entries"][0]["revision"].clone();
    assert_eq!(f.post(NSID, yes, MEMBER).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&f, list(false, "members"), PLAYER).await["archived"], true);
}

/// Ambiguous dates could shift a meeting to the wrong day. Half a pair
/// of names or unexpected metadata must not become a visible relationship.
#[tokio::test]
async fn story_days_and_names_are_distinct_from_scheduled_instants() {
    let f = Fixture::public().await;
    let mut meeting = create(false, "session", "Gathering");
    meeting["content"]["startsAt"] = "2028-02-29T20:30:00".into();
    assert_eq!(f.post(NSID, meeting, OWNER).await.0, StatusCode::BAD_REQUEST);
    let mut event = create(false, "event", "Reunion");
    for invalid in ["1900-02-29", "2000-04-31", "2000-2-29", "2000-02-29Z"] {
        event["content"]["date"] = invalid.into();
        assert_eq!(f.post(NSID, event.clone(), OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    event["content"]["date"] = "2000-02-29".into();
    let dated = call(&f, event, OWNER).await;
    let mut bond = create(false, "relationship", "Friends");
    bond["content"]["links"] = json!([dated["entries"][0]["id"]]);
    bond["content"]["fromName"] = "River".into();
    assert_eq!(f.post(NSID, bond.clone(), OWNER).await.0, StatusCode::BAD_REQUEST);
    bond["content"]["toName"] = "Jacques".into();
    let mut leak = bond.clone();
    leak["content"]["gmNote"] = "A secret".into();
    assert_eq!(f.post(NSID, leak, OWNER).await.0, StatusCode::BAD_REQUEST);
    call(&f, bond.clone(), OWNER).await;
    let member = call(&f, list(false, "members"), PLAYER).await;
    assert_eq!(member["entries"][0]["content"]["date"], "2000-02-29");
    assert_eq!(member["entries"][1]["content"], bond["content"]);
}
