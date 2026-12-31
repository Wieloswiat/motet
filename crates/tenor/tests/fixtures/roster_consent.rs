use std::sync::atomic::Ordering;

use atproto_record::tid::Tid;
use atproto_space::space_repo::OpAction;
use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_rosterconsent::NSID;
use motet_rules::Did;
use motet_tenor::spaces;
use serde_json::{Value, json};

use super::{
    Fixture, GM, LATE_APPLICANT, OPEN, OWNER, STRANGER, WORLD, WRITE_MEMBERSHIP, cutoff, gm_roles, invited, management,
    membership, turns::succeed, write,
};

fn status(actor: &str) -> Value {
    json!({"world":WORLD,"actor":actor,"action":"status"})
}

fn change(snapshot: &Value, action: &str) -> Value {
    json!({"world":WORLD, "actor":snapshot["actor"], "action":action, "op":Tid::new().encode(),
        "revision":snapshot["revision"], "rosterRevision":snapshot["rosterRevision"]})
}

pub(super) async fn accept(f: &Fixture, actor: &str) -> Value {
    let current = succeed(f, NSID, status(actor), actor).await;
    succeed(f, NSID, change(&current, "accept"), actor).await
}

/// The member needs no roster grant. An owner proxy, a spent status token,
/// or a signature from an inactive player must never suffice for consent.
#[tokio::test]
async fn only_the_current_hosted_player_can_see_or_change_permission() {
    let mut f = Fixture::public().await;
    gm_roles::join(&f).await;
    f.enable_conversion([81; 32]);
    let audit = f.audit().await;
    for actor in [GM, OWNER, LATE_APPLICANT] {
        assert_eq!(f.post(NSID, status(actor), actor).await.0, StatusCode::FORBIDDEN);
    }
    let active = invited::invited(&mut f).await;
    let token = f.token(STRANGER, WORLD, NSID);
    let (code, snapshot) = f.post_token(NSID, status(STRANGER), &token).await;
    assert_eq!(code, StatusCode::OK, "{snapshot}");
    assert_eq!(snapshot["consented"], false);
    assert_eq!(snapshot["revision"], "none");
    let request = change(&snapshot, "accept");
    for invalid in [
        token,
        f.token(STRANGER, WORLD, OPEN),
        f.token(STRANGER, OWNER, NSID),
        f.token(OWNER, WORLD, NSID),
    ] {
        assert!(!f.post_token(NSID, request.clone(), &invalid).await.0.is_success());
    }
    let mut extra = request.clone();
    extra["member"] = OWNER.into();
    assert_eq!(f.post(NSID, extra, STRANGER).await.0, StatusCode::BAD_REQUEST);
    active.store(false, Ordering::SeqCst);
    assert_eq!(
        f.post(NSID, request.clone(), STRANGER).await.0,
        StatusCode::UNAUTHORIZED
    );
    active.store(true, Ordering::SeqCst);
    assert_eq!(succeed(&f, NSID, status(STRANGER), STRANGER).await, snapshot);
    assert_eq!(succeed(&f, NSID, request.clone(), STRANGER).await["consented"], true);
    assert_eq!(f.post(NSID, status(STRANGER), OWNER).await.0, StatusCode::FORBIDDEN);
    active.store(false, Ordering::SeqCst);
    for input in [status(STRANGER), request] {
        assert_eq!(f.post(NSID, input, STRANGER).await.0, StatusCode::UNAUTHORIZED);
    }
    let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS).unwrap();
    assert!(
        !spaces::access(f.handle().reader(), &members, Some(STRANGER))
            .await
            .unwrap()
            .read
    );
    assert_eq!(f.audit().await, audit);
}

/// Checking only the scene policy overlooks Worlds with private profiles.
#[tokio::test]
async fn a_private_profile_cannot_collect_consent_for_public_conversion() {
    let mut f = Fixture::new().await;
    f.enable_conversion([84; 32]);
    gm_roles::join(&f).await;
    assert_eq!(f.post(NSID, status(STRANGER), STRANGER).await.0, StatusCode::FORBIDDEN);
}

/// Returning to the original unchecked state on withdrawal would allow a
/// delayed opt-in to undo it. Matching only the operation would do the same.
#[tokio::test]
async fn only_the_exact_latest_choice_can_be_retried_even_after_restart() {
    let mut f = Fixture::public().await;
    f.enable_conversion([82; 32]);
    gm_roles::join(&f).await;
    let snapshot = succeed(&f, NSID, status(STRANGER), STRANGER).await;
    let first = change(&snapshot, "accept");
    let receipt = succeed(&f, NSID, first.clone(), STRANGER).await;
    f.reopen().await;
    assert_eq!(succeed(&f, NSID, first.clone(), STRANGER).await, receipt);
    let mut changed = first.clone();
    changed["action"] = "revoke".into();
    assert_eq!(f.post(NSID, changed, STRANGER).await.0, StatusCode::CONFLICT);
    let mut changed = first.clone();
    changed["revision"] = receipt["revision"].clone();
    assert_eq!(f.post(NSID, changed, STRANGER).await.0, StatusCode::CONFLICT);
    let archived = management::archive(&f).await;
    let current = succeed(&f, NSID, status(STRANGER), STRANGER).await;
    let withdraw = change(&current, "revoke");
    let revoked = succeed(&f, NSID, withdraw.clone(), STRANGER).await;
    assert_eq!(revoked["consented"], false);
    assert_ne!(revoked["revision"], receipt["revision"]);
    assert_eq!(
        f.post(NSID, change(&revoked, "accept"), STRANGER).await.0,
        StatusCode::CONFLICT
    );
    f.reopen().await;
    assert_eq!(succeed(&f, NSID, withdraw, STRANGER).await, revoked);
    management::reopen(&f, &archived).await;
    for stale in [first, change(&snapshot, "accept")] {
        assert_eq!(f.post(NSID, stale, STRANGER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(succeed(&f, NSID, status(STRANGER), STRANGER).await, revoked);
}

/// A new arrival invalidates pending requests but not other members' choices.
/// Updating the player's own row must clear even a recorded yes, not just
/// invalidate the form. Closing must also block status and receipt replay.
#[tokio::test]
async fn permission_lasts_for_one_membership_but_requests_pin_the_roster() {
    let mut f = Fixture::public().await;
    f.enable_conversion([83; 32]);
    gm_roles::join(&f).await;
    let initial = succeed(&f, NSID, status(STRANGER), STRANGER).await;
    let confirmed = change(&initial, "accept");
    let shared = succeed(&f, NSID, confirmed.clone(), STRANGER).await;
    let row = |player: &str| {
        write(
            WRITE_MEMBERSHIP,
            player,
            &membership(player, &[spaces::WORLD_MEMBER_ROLE]),
        )
    };
    f.admin(vec![row(LATE_APPLICANT)]).await;
    for old in [confirmed.clone(), change(&shared, "revoke")] {
        assert_eq!(f.post(NSID, old, STRANGER).await.0, StatusCode::CONFLICT);
    }
    let current = succeed(&f, NSID, status(STRANGER), STRANGER).await;
    assert_eq!(current["consented"], true);
    assert_eq!(current["revision"], shared["revision"]);
    assert_ne!(current["rosterRevision"], shared["rosterRevision"]);
    assert_eq!(
        succeed(&f, NSID, status(LATE_APPLICANT), LATE_APPLICANT).await["consented"],
        false
    );
    for input in [status(STRANGER), change(&current, "revoke")] {
        assert_eq!(f.post(NSID, input, LATE_APPLICANT).await.0, StatusCode::FORBIDDEN);
    }
    let mut update = row(STRANGER);
    update.action = OpAction::Update;
    f.admin(vec![update]).await;
    let fresh = succeed(&f, NSID, status(STRANGER), STRANGER).await;
    assert_eq!(fresh["consented"], false);
    assert_eq!(fresh["revision"], "none");
    assert_eq!(f.post(NSID, confirmed, STRANGER).await.0, StatusCode::CONFLICT);
    let retry = change(&fresh, "accept");
    let receipt = succeed(&f, NSID, retry.clone(), STRANGER).await;
    cutoff::owner_start(&f, "close").await;
    for input in [status(STRANGER), retry, change(&receipt, "revoke")] {
        assert_eq!(f.post(NSID, input, STRANGER).await.0, StatusCode::FORBIDDEN);
    }
}
