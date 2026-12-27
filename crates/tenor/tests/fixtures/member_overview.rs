use std::sync::atomic::Ordering;

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_manageworld::NSID as MANAGE;
use motet_lexicons::at_motet_pilot_play_memberoverview::NSID;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use serde_json::json;

use super::{Fixture, OWNER, STRANGER, WORLD, invited, management, memberships};

async fn update(f: &Fixture) {
    let (status, current) = f.post(MANAGE, json!({"world":WORLD,"action":"get"}), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    let details = json!({"displayName":"The watch", "joinPolicy":"invite", "description":"Overnight.",
        "config":{"theme":{"preset":"neon"},"sheetFields":[], "rules":"Save a seat.",
            "recruiting":{"notice":"Not a player notice"}}});
    let save = json!({"world":WORLD,"op":"setup","action":"save","revision":current.get("revision").expect("current revision"),"details":details});
    let (status, saved) = f.post(MANAGE, save, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
}

/// Joining opens the table, not the recruitment form. A still-valid token
/// must not let a former member keep reading after leaving.
#[tokio::test]
async fn only_current_players_can_see_the_details_the_owner_shared() {
    let mut f = Fixture::with_scene_policy(true).await;
    let active = invited::invited(&mut f).await;
    let get = json!({"world":WORLD});
    let (_, offer) = f.post(MEMBERSHIP, memberships::invite("invite"), OWNER).await;
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    assert_eq!(f.post(NSID, get.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let (status, joined) = f.post(MEMBERSHIP, accept, STRANGER).await;
    assert_eq!(status, StatusCode::OK, "{joined}");
    update(&f).await;
    let token = f.token(STRANGER, WORLD, NSID);
    let (status, shown) = f.post_token(NSID, get.clone(), &token).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(
        shown["details"],
        json!({"displayName":"The watch","description":"Overnight.","joinPolicy":"invite",
        "config":{"rules":"Save a seat.","theme":{"preset":"neon"}}})
    );
    assert_eq!(shown["owner"], false);
    assert!(!f.post_token(NSID, get.clone(), &token).await.0.is_success());
    active.store(false, Ordering::SeqCst);
    assert_eq!(f.post(NSID, get.clone(), STRANGER).await.0, StatusCode::UNAUTHORIZED);
    active.store(true, Ordering::SeqCst);
    let archived = management::archive(&f).await;
    let (_, read_only) = f.post(NSID, get.clone(), STRANGER).await;
    assert_eq!(read_only["archived"], true);
    assert_eq!(read_only["details"], shown["details"]);
    management::reopen(&f, &archived).await;
    let stale = f.token(STRANGER, WORLD, NSID);
    let leave = memberships::respond(&joined["revision"], "leave");
    assert_eq!(f.post(MEMBERSHIP, leave, STRANGER).await.0, StatusCode::OK);
    assert_eq!(f.post_token(NSID, get, &stale).await.0, StatusCode::FORBIDDEN);
}
