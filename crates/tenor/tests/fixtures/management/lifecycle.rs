use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_applications::NSID as APPLICATIONS;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_lexicons::at_motet_pilot_play_sceneturn::NSID as TURN;
use motet_rules::Did;
use motet_tenor::{publication, repo, spaces};
use serde_json::{Value, json};

use super::{METHOD, archive, get, owner, public_config, reopen, save, set_owner_scopes, transition};
use crate::private_admission::{personal_pds, submit};
use crate::{
    ADMIT, CLOSE, CONTROLS, Fixture, GM, LATE_APPLICANT, OPEN, OPEN_MEMBERS, OWNER, PLAYER, SET_CAST, STRANGER, WORLD,
    private_input,
};

async fn call(f: &Fixture, method: &str, body: Value, actor: &str) -> Value {
    let (status, reply) = f.post(method, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{method}: {reply}");
    reply
}

/// Returning an old receipt or comparing only the restored profile and config
/// CIDs could make a lost reply or a stale tab undo a later transition.
#[tokio::test]
async fn archive_and_reopen_require_the_current_revision_but_retries_return_live_settings() {
    let mut f = Fixture::public().await;
    let original = save("configure", &owner(&f, get()).await);
    let saved = owner(&f, original.clone()).await;
    let finish = transition("archive", "finish", &saved);
    let archived = owner(&f, finish.clone()).await;
    let mut expected = saved["details"].clone();
    expected["config"]["archived"] = true.into();
    assert_eq!(archived["details"], expected);
    assert_eq!(public_config(&f).await.1["value"]["config"], expected["config"]);

    f.reopen().await;
    assert_eq!(owner(&f, finish.clone()).await, archived);
    assert_eq!(owner(&f, original).await, saved);
    for conflict in [
        save("overwrite", &archived),
        transition("archive", "again", &archived),
        transition("reopen", "finish", &archived),
        transition("reopen", "finish", &saved),
        transition("reopen", "stale", &saved),
    ] {
        assert_eq!(f.post(METHOD, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(owner(&f, get()).await, archived);
    let resume = transition("reopen", "resume", &archived);
    let restored = owner(&f, resume.clone()).await;
    assert_eq!(restored["details"], saved["details"]);
    assert_eq!(public_config(&f).await.1["value"]["config"], saved["details"]["config"]);
    for conflict in [transition("archive", "old-tab", &saved), save("resume", &restored)] {
        assert_eq!(f.post(METHOD, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    let mut edit = save("revise", &restored);
    edit["details"]["config"]["rules"] = "No hints.".into();
    let revised = owner(&f, edit).await;
    f.reopen().await;
    for body in [finish, resume, get()] {
        assert_eq!(owner(&f, body).await, revised);
    }
    let audit = f.audit().await;
    assert_eq!(audit.len(), 4, "only the two saves and two transitions commit");
    for verb in ["archive", "reopen"] {
        let action = format!("{METHOD}.{verb}");
        assert_eq!(audit.iter().filter(|row| row["action"] == action).count(), 1);
    }
}

/// Letting a regular save set the flag, or accepting settings alongside an
/// archive request, would bypass the separate owner decision.
#[tokio::test]
async fn saving_and_archiving_cannot_be_combined() {
    let f = Fixture::public().await;
    let current = owner(&f, get()).await;
    for value in [true, false] {
        let mut edit = save("edit", &current);
        edit["details"]["config"]["archived"] = value.into();
        assert_eq!(f.post(METHOD, edit, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let mut mixed = save("mixed", &current);
    mixed["action"] = "archive".into();
    assert_eq!(f.post(METHOD, mixed, OWNER).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(owner(&f, get()).await, current);
}

/// A GM, spent token or old success cannot substitute for the owner's current
/// config write grant, even when the owner can still read settings.
#[tokio::test]
async fn both_transitions_and_receipts_require_the_owner_and_current_grants() {
    let f = Fixture::public().await;
    let request = transition("archive", "end", &owner(&f, get()).await);
    assert_eq!(f.post(METHOD, request.clone(), GM).await.0, StatusCode::FORBIDDEN);
    let token = f.token(OWNER, WORLD, METHOD);
    let (status, archived) = f.post_token(METHOD, request.clone(), &token).await;
    assert_eq!(status, StatusCode::OK, "{archived}");
    let resume = transition("reopen", "resume", &archived);
    assert_eq!(
        f.post_token(METHOD, resume.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.post(METHOD, resume.clone(), GM).await.0, StatusCode::FORBIDDEN);
    set_owner_scopes(&f, &["space:*?authority=*&collection=*", "rpc:*"]).await;
    for body in [request, resume] {
        assert_eq!(f.post(METHOD, body, OWNER).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(owner(&f, get()).await, archived);
}

/// Creating a missing config can archive a legacy World, but reopening it
/// then requires update permission. A create-only grant must not strand it.
#[tokio::test]
async fn first_archive_requires_the_authority_to_reopen() {
    let public = Fixture::public().await;
    set_owner_scopes(
        &public,
        &[
            "repo:at.motet.pilot.worldConfig?action=create",
            "space:*?authority=*&collection=*",
            "rpc:*",
        ],
    )
    .await;
    let mut private = Fixture::with_scene_policy(true).await;
    private.members_play = true;
    set_owner_scopes(
        &private,
        &[
            "space:*?collection=*&action=read",
            "space:*?collection=group.opensocial.profile&action=update",
            "space:*?collection=at.motet.pilot.worldConfig&action=create",
            "rpc:*",
        ],
    )
    .await;
    for f in [&public, &private] {
        let initial = owner(f, get()).await;
        let request = transition("archive", "pause", &initial);
        assert_eq!(f.post(METHOD, request, OWNER).await.0, StatusCode::FORBIDDEN);
        assert_eq!(owner(f, get()).await, initial);
        // A first save must work, or the denial could just mean create was missing.
        owner(f, save("configure", &initial)).await;
    }
}

async fn invite(f: &Fixture) -> Value {
    let offer = json!({"world":WORLD,"action":"invite","member":STRANGER,"op":"invite"});
    call(f, MEMBERSHIP, offer, OWNER).await
}

fn accept(roster: &Value) -> Value {
    let revision = roster.pointer("/invitations/0/revision").expect("invitation revision");
    json!({"world":WORLD,"action":"accept","op":"join","revision":revision})
}

/// Creating config for an old profile must not activate its unconfirmed
/// open policy, or cancel the invitation that existed before archive.
#[tokio::test]
async fn legacy_worlds_keep_the_same_invitation_without_opening_recruitment() {
    let profile = spaces::ProfileInput {
        public: true,
        join_policy: Some("open".into()),
        ..spaces::ProfileInput::default()
    };
    let f = Fixture::with_profile(false, profile).await;
    let roster = invite(&f).await;
    let archived = archive(&f).await;
    let replay = invite(&f).await;
    assert_eq!(replay["archived"], true);
    assert_eq!(replay["invitations"], roster["invitations"]);
    let check = json!({"world":WORLD,"action":"status"});
    let invited = call(&f, MEMBERSHIP, check.clone(), STRANGER).await;
    assert_eq!(invited["archived"], true);
    assert_eq!(invited["revision"], roster["invitations"][0]["revision"]);
    assert!(
        call(&f, MEMBERSHIP, check, LATE_APPLICANT)
            .await
            .get("archived")
            .is_none()
    );
    let new_offer = json!({"world":WORLD,"action":"invite","member":LATE_APPLICANT,"op":"new"});
    assert_eq!(f.post(MEMBERSHIP, new_offer, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(
        f.post(MEMBERSHIP, accept(&roster), STRANGER).await.0,
        StatusCode::CONFLICT
    );
    let restored = reopen(&f, &archived).await;
    assert_eq!(restored["details"]["joinPolicy"], "invite");
    let status = json!({"world":WORLD,"action":"status"});
    let terms = call(&f, APPLICATIONS, status, LATE_APPLICANT).await;
    let join = json!({"world":WORLD,"op":"join","action":"join","revision":terms["revision"]});
    assert_eq!(f.post(APPLICATIONS, join, LATE_APPLICANT).await.0, StatusCode::CONFLICT);
    assert_eq!(
        call(&f, MEMBERSHIP, accept(&roster), STRANGER).await["status"],
        "member"
    );
}

/// Checking only the saved join policy would let players join an archived
/// World. Reopening must not change the terms the player accepted.
#[tokio::test]
async fn open_join_pauses_without_changing_the_terms() {
    let f = Fixture::public().await;
    let mut edit = save("open", &owner(&f, get()).await);
    edit["details"]["joinPolicy"] = "open".into();
    owner(&f, edit).await;
    let status = json!({"world":WORLD,"action":"status"});
    let terms = call(&f, APPLICATIONS, status.clone(), STRANGER).await;
    let join = json!({"world":WORLD,"op":"join","action":"join","revision":terms["revision"]});
    let archived = archive(&f).await;
    assert_eq!(call(&f, APPLICATIONS, status, STRANGER).await["closed"], true);
    assert_eq!(
        f.post(APPLICATIONS, join.clone(), STRANGER).await.0,
        StatusCode::CONFLICT
    );
    reopen(&f, &archived).await;
    assert_eq!(call(&f, APPLICATIONS, join, STRANGER).await["member"], true);
}

async fn open_applications(f: &Fixture) -> Value {
    let mut edit = save("recruit", &owner(f, get()).await);
    *edit.pointer_mut("/details/joinPolicy").expect("fixture join policy") = "approval".into();
    let config = edit
        .pointer_mut("/details/config")
        .and_then(Value::as_object_mut)
        .expect("World settings");
    config.insert(
        "recruiting".into(),
        json!({"fields":[
            {"id":"name","kind":"short","label":"Character","required":true},
            {"id":"pace","kind":"short","label":"Posting pace","required":true}
        ]}),
    );
    owner(f, edit).await;
    let status = json!({"world":WORLD,"action":"status"});
    let terms = call(f, APPLICATIONS, status, STRANGER).await;
    let revision = terms.get("revision").expect("application terms");
    json!({"world":WORLD,"action":"submit","op":"apply","revision":revision,"answers":[
        {"id":"name","value":["Tamsin"]}, {"id":"pace","value":["Weekly"]}
    ]})
}

/// Closing intake alone would still let the owner ask for changes while archived.
/// Reopening must allow approval of the original submission without a new draft.
#[tokio::test]
async fn archive_pauses_application_review_without_changing_the_pending_version() {
    let f = Fixture::public().await;
    let apply = open_applications(&f).await;
    let sent = call(&f, APPLICATIONS, apply.clone(), STRANGER).await;
    let version = &sent["applications"][0]["version"];
    let revise = json!({"world":WORLD,"action":"revise","member":STRANGER,"op":"ask",
        "version":version,"note":"Which day?"});
    let approve = json!({"world":WORLD,"action":"accept","member":STRANGER,"op":"approve",
        "version":version,"revision":sent["revision"]});
    let mut edit = apply.clone();
    edit["op"] = "edit".into();
    edit["version"] = version.clone();
    edit["answers"][1]["value"] = json!(["Daily"]);
    let archived = archive(&f).await;
    for (actor, body) in [
        (STRANGER, edit),
        (OWNER, revise),
        (OWNER, approve.clone()),
        (LATE_APPLICANT, apply.clone()),
    ] {
        let (status, reply) = f.post(APPLICATIONS, body, actor).await;
        assert_eq!(status, StatusCode::CONFLICT, "{reply}");
    }
    let retry = call(&f, APPLICATIONS, apply.clone(), STRANGER).await;
    assert_eq!(retry["closed"], true);
    assert_eq!(retry["applications"], sent["applications"]);
    reopen(&f, &archived).await;
    let accepted = call(&f, APPLICATIONS, approve, OWNER).await;
    assert_eq!(accepted["applications"][0]["status"], "accepted");
    let late = call(&f, APPLICATIONS, apply, LATE_APPLICANT).await;
    assert_eq!(late["applications"][0]["status"], "pending");
}

/// A blanket write ban would strand private answers. Retrying a submission
/// must not restore them after either party closes it during archive.
#[tokio::test]
async fn archived_applications_can_still_be_withdrawn_or_declined() {
    let f = Fixture::public().await;
    let apply = open_applications(&f).await;
    let first = call(&f, APPLICATIONS, apply.clone(), STRANGER).await;
    let second = call(&f, APPLICATIONS, apply.clone(), LATE_APPLICANT).await;
    let archived = archive(&f).await;
    let withdraw = json!({"world":WORLD,"action":"withdraw","op":"withdraw",
        "version":first["applications"][0]["version"]});
    let decline = json!({"world":WORLD,"action":"decline","member":LATE_APPLICANT,"op":"decline",
        "version":second["applications"][0]["version"]});
    call(&f, APPLICATIONS, withdraw, STRANGER).await;
    call(&f, APPLICATIONS, decline, OWNER).await;
    reopen(&f, &archived).await;
    for (actor, body, status) in [
        (STRANGER, apply.clone(), "withdrawn"),
        (LATE_APPLICANT, apply, "declined"),
    ] {
        let retry = call(&f, APPLICATIONS, body, actor).await;
        let entry = &retry["applications"][0];
        assert_eq!(entry["status"], status);
        assert!(entry.get("answers").is_none());
        assert!(entry.get("fields").is_none());
    }
}

/// Archiving before publication must not lose an accepted post, close the
/// scene, admit new posts, or put a second copy of a retry in the queue.
#[tokio::test]
async fn public_archive_drains_accepted_posts_and_preserves_play_after_restart() {
    let mut f = Fixture::public().await;
    let input = json!({"op":"start","world":WORLD,"title":"Dawn","cast":[PLAYER]});
    let opened = call(&f, OPEN, input.clone(), GM).await;
    let key = opened["scene"].as_str().expect("scene key");
    let before = f.get_scene(key).await;
    let admitted = f.admit(key, PLAYER, "accepted").await;
    assert_eq!(admitted["status"], "admitted");
    let archived = archive(&f).await;
    f.reopen().await;
    assert_eq!(call(&f, OPEN, input, GM).await, opened);
    assert_eq!(f.admit(key, PLAYER, "accepted").await, admitted);
    let next = json!({"op":"next","world":WORLD,"title":"Dusk"});
    let post = json!({"world":WORLD,"op":"new","post":{
        "uri":format!("at://{PLAYER}/at.motet.pilot.post/new"),
        "cid":atproto_dasl::cid::compute_cid(b"new").to_string()
    }});
    let close = json!({"op":"close","world":WORLD,"scene":key,"swapRecord":opened["cid"]});
    let cast = json!({"op":"cast","world":WORLD,"scene":key,"swapRecord":opened["cid"],"cast":[]});
    for (method, body, actor) in [
        (ADMIT, post.clone(), PLAYER),
        (OPEN, next.clone(), GM),
        (SET_CAST, cast, GM),
        (CLOSE, close, GM),
    ] {
        let (status, reply) = f.post(method, body, actor).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method}: {reply}");
    }
    let drained = publication::drain(f.handle()).await.expect("publications drain");
    assert_eq!((drained.published, drained.failed), (1, 0));
    assert_eq!(f.get_scene(key).await, before);
    reopen(&f, &archived).await;
    let resumed = call(&f, ADMIT, post, PLAYER).await;
    assert_eq!(resumed["status"], "admitted");
    assert_eq!(resumed["epoch"], admitted["epoch"]);
    assert_ne!(resumed["seq"], admitted["seq"]);
    call(&f, OPEN, next, GM).await;
}

/// Resetting the turn on reopen would change who is up or silently move the
/// deadline. Disabling only the controls would still allow a stale tab to pass.
#[tokio::test]
async fn archiving_preserves_the_turn_and_disables_scene_controls() {
    let f = Fixture::public().await;
    let input = json!({"op":"start","world":WORLD,"title":"Watch","cast":[PLAYER],"turnDays":7});
    let scene = call(&f, OPEN, input, OWNER).await;
    let status = json!({"world":WORLD,"scene":scene["scene"],"action":"status"});
    let turn = call(&f, TURN, status.clone(), OWNER).await;
    let pass = json!({"world":WORLD,"scene":scene["scene"],"action":"pass","op":"pass",
        "revision":turn["revision"],"swapRecord":scene["cid"]});
    let archived = archive(&f).await;
    assert_eq!(
        f.controls(WORLD, &f.token(OWNER, WORLD, CONTROLS)).await,
        (
            StatusCode::OK,
            json!({
                "setCast":false,"close":false,"orderedTurns":true,"characterCast":true,
                "exactPublicEdits":true,"sceneTools":true,"moveScene":true
            })
        )
    );
    let paused = call(&f, TURN, status.clone(), OWNER).await;
    assert_eq!(paused["archived"], true);
    assert_eq!(paused["current"], OWNER);
    assert_eq!(paused["dueAt"], turn["dueAt"]);
    assert_eq!(paused["canPass"], false);
    assert_eq!(paused["canAssign"], false);
    assert!(paused.get("eligible").is_none());
    assert_eq!(f.post(TURN, pass.clone(), OWNER).await.0, StatusCode::CONFLICT);
    reopen(&f, &archived).await;
    assert_eq!(call(&f, TURN, status, OWNER).await, turn);
    assert_eq!(call(&f, TURN, pass, OWNER).await["current"], PLAYER);
}

/// A generic read-only gate could strand private admission retries or lock
/// members out of their Space. Falling back to public settings would leak it.
#[tokio::test]
async fn private_archive_preserves_reader_access_and_publication_receipts() {
    let mut f = Fixture::with_scene_policy(true).await;
    f.members_play = true;
    let world = Did::new(WORLD);
    let head = repo::head(f.handle().reader(), &world).await.expect("repo head");
    let current = owner(&f, get()).await;
    let saved = owner(&f, save("private", &current)).await;
    let opened = f
        .open_members(private_input("open"), &f.token(GM, WORLD, OPEN_MEMBERS))
        .await
        .expect("open private scene");
    let space = opened["space"].as_str().expect("scene Space");
    let roster = invite(&f).await;
    let joined = call(&f, MEMBERSHIP, accept(&roster), STRANGER).await;
    let (pds, task) = personal_pds(&f, space.parse().expect("private Space URI")).await;
    let request = submit(&pds, "first");
    let admitted = call(&f, ADMIT, request.clone(), PLAYER).await;
    assert_eq!(admitted["published"], true);

    let archived = archive(&f).await;
    f.reopen().await;
    assert_eq!(owner(&f, get()).await, archived);
    assert_eq!(archived["details"]["config"]["archived"], true);
    assert_eq!(archived["membersOnly"], true);
    assert_eq!(archived["public"], false);
    assert!(!public_config(&f).await.0.is_success());
    assert_eq!(f.reader_access(space, PLAYER).await.0, StatusCode::OK);
    assert_eq!(f.reader_access(space, LATE_APPLICANT).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::OK);
    let leave = json!({"world":WORLD,"action":"leave","op":"leave","revision":joined["revision"]});
    call(&f, MEMBERSHIP, leave, STRANGER).await;
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&f, ADMIT, request, PLAYER).await, admitted);
    let post = submit(&pds, "next");
    assert_eq!(f.post(ADMIT, post.clone(), PLAYER).await.0, StatusCode::FORBIDDEN);
    let refused = f
        .open_members(private_input("new"), &f.token(GM, WORLD, OPEN_MEMBERS))
        .await;
    assert!(matches!(
        refused,
        Err(motet_xrpc::XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            ..
        })
    ));

    let restored = reopen(&f, &archived).await;
    assert_eq!(restored["details"], saved["details"]);
    assert_eq!(f.reader_access(space, STRANGER).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&f, ADMIT, post, PLAYER).await["published"], true);
    assert_eq!(repo::head(f.handle().reader(), &world).await.expect("repo head"), head);
    task.abort();
}
