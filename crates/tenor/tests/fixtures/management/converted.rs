use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_applications::NSID as APPLICATIONS;
use motet_lexicons::at_motet_pilot_play_membercharacters::NSID as CHARACTERS;
use motet_lexicons::at_motet_pilot_play_memberoverview::NSID as OVERVIEW;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_rules::Did;
use motet_tenor::{spaces, store::keys};
use serde_json::json;

use super::{METHOD, PROFILE, archive, get, owner, public_config, reopen, save, transition};
use crate::{Fixture, OWNER, STRANGER, WORLD, away, conversion, memberships, turns::succeed};

async fn profile_cid(f: &Fixture) -> String {
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META).expect("World metadata Space");
    spaces::record(f.handle().reader(), &meta, PROFILE, "self")
        .await
        .expect("read metadata Space")
        .expect("existing profile")
        .cid
}

/// Editing or archiving a converted World must not update the old public
/// profile, leak private settings through receipts or revive old editor tabs.
#[tokio::test]
async fn conversion_keeps_owner_edits_private_across_archive_and_replay() {
    let mut f = Fixture::public().await;
    let mut first = save("publish", &owner(&f, get()).await);
    first["details"]["config"]["sheetFields"] = json!([]);
    let table = first["details"].clone();
    first["details"]["joinPolicy"] = "open".into();
    first["details"]["config"]["recruiting"] = json!({"notice":"Accepting players"});
    first["details"]["config"]["sheetMappings"] = json!([]);
    first["details"]["config"]["locations"] = json!([{"id":"3jzfcijpj2z2a","name":"The loft"}]);
    let published = owner(&f, first.clone()).await;
    let profile = profile_cid(&f).await;
    let config = public_config(&f).await;
    assert_eq!(config.0, StatusCode::OK);
    conversion::convert(&mut f).await;
    let events = f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap();
    let current = owner(&f, get()).await;
    assert_eq!(current["public"], false);
    assert_eq!(current["membersOnly"], true);
    assert_eq!(current["details"], table);
    for stale in [first, save("publish", &current), save("old-tab", &published)] {
        assert_eq!(f.post(METHOD, stale, OWNER).await.0, StatusCode::CONFLICT);
    }
    let mut open = save("open", &current);
    open["details"]["joinPolicy"] = "open".into();
    assert_eq!(f.post(METHOD, open, OWNER).await.0, StatusCode::FORBIDDEN);
    let terms = json!({"world":WORLD,"action":"status"});
    assert_eq!(f.post(APPLICATIONS, terms, STRANGER).await.0, StatusCode::FORBIDDEN);

    let name = "Moonless-Tower";
    let rules = "Keep the lighthouse dark";
    let mut edit = save(name, &current);
    edit["details"]["displayName"] = name.into();
    edit["details"]["config"]["rules"] = rules.into();
    let saved = owner(&f, edit.clone()).await;
    f.reopen().await;
    assert_eq!(owner(&f, get()).await, saved);
    assert_eq!(owner(&f, edit).await, saved);
    let archived = archive(&f).await;
    assert_eq!(archived["details"]["config"]["archived"], true);
    assert_eq!(
        f.post(METHOD, save("blocked", &archived), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let restored = reopen(&f, &archived).await;
    assert_eq!(restored["details"], saved["details"]);
    assert_eq!(owner(&f, transition("archive", "archive", &saved)).await, restored);
    assert_eq!(
        f.post(METHOD, save("stale", &saved), OWNER).await.0,
        StatusCode::CONFLICT
    );
    away::assert_sealed(&f, &[name, rules]).await;
    assert_eq!(public_config(&f).await, config);
    assert_eq!(profile_cid(&f).await, profile);
    assert_eq!(
        f.handle().reader().scan(keys::EVENTS, None, usize::MAX).await.unwrap(),
        events
    );
}

/// Copying just the member overview would silently let new cards omit
/// required fields. Copying the whole config would keep application mappings.
#[tokio::test]
async fn conversion_preserves_the_character_template_but_not_the_application_form() {
    let mut f = Fixture::public().await;
    let fields = json!([{"id":"rank","label":"Rank","kind":"number","required":true}]);
    let mut setup = save("publish", &owner(&f, get()).await);
    setup["details"]["config"] = json!({
        "sheetFields":fields,
        "recruiting":{"fields":[{"id":"level","label":"Level","kind":"number","required":true}]},
        "sheetMappings":[{"question":"level","target":"rank"}]
    });
    owner(&f, setup).await;
    conversion::convert(&mut f).await;
    f.reopen().await;
    let settings = owner(&f, get()).await;
    assert_eq!(settings["details"]["config"], json!({"sheetFields":fields}));
    let overview = succeed(&f, OVERVIEW, json!({"world":WORLD}), OWNER).await;
    assert!(overview.pointer("/details/config/sheetFields").is_none());

    let mut create = json!({"world":WORLD,"action":"create","op":"ranked","name":"Crow"});
    assert_eq!(f.post(CHARACTERS, create.clone(), OWNER).await.0, StatusCode::CONFLICT);
    create["sheet"] = json!({"fields":fields,"answers":[{"id":"rank","value":["1"]}]});
    let result = succeed(&f, CHARACTERS, create, OWNER).await;
    assert_eq!(result["entries"][0]["sheet"]["fields"], fields);
}

/// A legacy public World may have no public config to freeze. Even then an
/// invitation alone never authorizes reading the owner's new table details.
#[tokio::test]
async fn converted_players_get_the_private_overview_only_while_members() {
    let mut f = Fixture::public().await;
    let profile = profile_cid(&f).await;
    conversion::convert(&mut f).await;
    let current = owner(&f, get()).await;
    let edit = save("first-private", &current);
    let saved = owner(&f, edit).await;
    let read = json!({"world":WORLD});
    let offer = succeed(
        &f,
        MEMBERSHIP,
        memberships::private(memberships::invite("invite")),
        OWNER,
    )
    .await;
    assert_eq!(f.post(OVERVIEW, read.clone(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let accept = memberships::respond(&offer["invitations"][0]["revision"], "accept");
    let joined = succeed(&f, MEMBERSHIP, memberships::private(accept), STRANGER).await;
    assert_eq!(f.post(METHOD, get(), STRANGER).await.0, StatusCode::FORBIDDEN);
    let overview = succeed(&f, OVERVIEW, read.clone(), STRANGER).await;
    assert_eq!(overview["details"], saved["details"]);
    archive(&f).await;
    assert_eq!(succeed(&f, OVERVIEW, read.clone(), STRANGER).await["archived"], true);
    let leave = memberships::respond(&joined["revision"], "leave");
    succeed(&f, MEMBERSHIP, memberships::private(leave), STRANGER).await;
    assert_eq!(f.post(OVERVIEW, read, STRANGER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(profile_cid(&f).await, profile);
    assert!(!public_config(&f).await.0.is_success());
}
