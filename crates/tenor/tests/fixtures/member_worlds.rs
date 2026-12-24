use std::sync::atomic::Ordering;

use axum::http::StatusCode;
use motet_lexicons::at_motet_pilot_play_listmemberworlds::NSID;
use motet_lexicons::at_motet_pilot_play_membership::NSID as MEMBERSHIP;
use motet_rules::Did;
use motet_tenor::keys::Purpose;
use motet_tenor::shard::{Op, Txn};
use motet_tenor::spaces::{ProfileInput, SpaceError};
use motet_tenor::world::{WorldInfo, bootstrap_members_only};
use serde_json::{Value, json};

use super::{Fixture, MEMBER, OWNER, STRANGER, WORLD, invited};

async fn request(f: &Fixture, actor: &str, body: Value) -> (StatusCode, Value) {
    f.post_token(NSID, body, &f.token(actor, f.hosting.service_did(), NSID))
        .await
}

async fn page(f: &Fixture, actor: &str, body: Value) -> Value {
    let (status, reply) = request(f, actor, body).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply.get("actor").and_then(Value::as_str), Some(actor));
    reply
}

async fn change(f: &Fixture, actor: &str, body: Value) -> Value {
    let (status, reply) = f.post(MEMBERSHIP, body, actor).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    reply
}

/// A World audience, caller-supplied DID or spent token must not unlock an
/// account-wide listing. Public-scene Worlds may still have private profiles.
#[tokio::test]
async fn only_a_fresh_tenor_token_lists_its_own_relationships() {
    let f = Fixture::new().await;
    assert_eq!(f.post(NSID, json!({}), OWNER).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        request(&f, STRANGER, json!({"actor":OWNER})).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(page(&f, STRANGER, json!({})).await["worlds"], json!([]));
    let token = f.token(MEMBER, f.hosting.service_did(), NSID);
    let (status, reply) = f.post_token(NSID, json!({}), &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        reply,
        json!({"actor":MEMBER,"worlds":[{
            "did":WORLD, "handle":"fixture.motet.test", "membersOnly":false, "status":"member"
        }]})
    );
    assert_eq!(f.post_token(NSID, json!({}), &token).await.0, StatusCode::UNAUTHORIZED);
}

/// A stale invitation index would keep showing a removed player the World.
/// A tenor-wide method could also bypass the invited PDS check on each page.
#[tokio::test]
async fn private_listing_checks_the_current_account_and_relationship() {
    let mut f = Fixture::with_scene_policy(true).await;
    assert_eq!(page(&f, OWNER, json!({})).await["worlds"], json!([]));
    let active = invited::invited(&mut f).await;
    assert_eq!(page(&f, OWNER, json!({})).await["worlds"][0]["status"], "owner");
    let invite = json!({"world":WORLD, "action":"invite", "member":STRANGER, "op":"invite"});
    let invited = change(&f, OWNER, invite).await;
    assert_eq!(
        page(&f, STRANGER, json!({})).await["worlds"],
        json!([{
            "did":WORLD, "handle":"fixture.motet.test", "membersOnly":true, "status":"invited"
        }])
    );
    active.store(false, Ordering::SeqCst);
    assert_eq!(page(&f, STRANGER, json!({})).await["worlds"], json!([]));
    active.store(true, Ordering::SeqCst);
    let accept =
        json!({"world":WORLD, "action":"accept", "revision":invited["invitations"][0]["revision"], "op":"join"});
    change(&f, STRANGER, accept).await;
    assert_eq!(page(&f, STRANGER, json!({})).await["worlds"][0]["status"], "member");
    let roster = change(&f, OWNER, json!({"world":WORLD,"action":"status"})).await;
    let remove = json!({
        "world": WORLD, "member": STRANGER, "action": "remove", "op": "remove",
        "revision": roster["members"][0]["revision"]
    });
    change(&f, OWNER, remove).await;
    f.reopen().await;
    assert_eq!(page(&f, STRANGER, json!({})).await["worlds"], json!([]));
}

struct EarlierWorlds(usize);

impl Op for EarlierWorlds {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let raw = txn
            .get(&motet_tenor::store::keys::world_info(&Did::new(WORLD)))
            .await?
            .expect("fixture World");
        let mut info: WorldInfo = serde_json::from_slice(&raw)?;
        for suffix in ('a'..='z').take(self.0) {
            info.did = Did::new(format!("did:plc:aaaaaaaaaaaaaaaaaaaaaaa{suffix}"));
            info.document.id = info.did.to_string();
            info.handle = format!("earlier-{suffix}.motet.test");
            txn.generate_key(&info.did, Purpose::Signing).expect("signing key");
            txn.generate_key(&info.did, Purpose::Kem).expect("KEM key");
            let profile = ProfileInput {
                public: true,
                display_name: Some(format!("World {suffix}")),
                ..ProfileInput::default()
            };
            bootstrap_members_only(txn, &info, profile).await?;
        }
        Ok(())
    }
}

pub(super) async fn earlier_worlds(f: &Fixture, count: usize) {
    f.handle()
        .run(EarlierWorlds(count))
        .await
        .expect("writer response")
        .expect("bootstrap Worlds");
}

/// A PDS move must neither hide public ownership nor carry over the same
/// account's private relationships, even when its signing key stays the same.
#[tokio::test]
async fn moved_owner_lists_only_public_worlds_on_an_invited_tenor() {
    let mut f = Fixture::new().await;
    let _active = invited::invited(&mut f).await;
    earlier_worlds(&f, 1).await;
    let router = f.router();
    let token = || f.token(OWNER, f.hosting.service_did(), NSID);
    let (status, hosted) = Fixture::send(router.clone(), NSID, json!({}), &token()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(hosted["worlds"][0]["displayName"], "World a");
    assert_eq!(hosted["worlds"][1]["did"], WORLD);

    invited::document(&f, OWNER, "https://elsewhere.test");
    assert_eq!(
        request(&f, OWNER, json!({"includePrivate":true})).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, visible) = Fixture::send(router, NSID, json!({}), &token()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        visible,
        json!({"actor":OWNER,"worlds":[{
            "did":WORLD, "handle":"fixture.motet.test", "membersOnly":false, "status":"owner"
        }]})
    );
}

/// Rate limiting cannot silently turn a directory into a partial result or
/// spend the token. A successful public-only page must still spend it once.
#[tokio::test]
async fn unavailable_player_status_leaves_the_directory_request_retryable() {
    let mut f = Fixture::new().await;
    let _active = invited::invited(&mut f).await;
    let invite = json!({"world":WORLD,"action":"invite","member":invited::BUSY,"op":"invite"});
    change(&f, OWNER, invite).await;
    let token = f.token(invited::BUSY, f.hosting.service_did(), NSID);
    assert_eq!(
        f.post_token(NSID, json!({}), &token).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    invited::document(&f, invited::BUSY, "https://elsewhere.test");
    let (status, reply) = f.post_token(NSID, json!({}), &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reply["worlds"][0]["status"], "invited");
    assert_eq!(f.post_token(NSID, json!({}), &token).await.0, StatusCode::UNAUTHORIZED);
}

/// Paging after filtering could scan the entire shard. A raw continuation
/// could expose a hidden World or let another account reuse a cursor.
#[tokio::test]
async fn empty_pages_can_continue_but_only_for_the_original_player() {
    let mut f = Fixture::new().await;
    f.members_play = true;
    earlier_worlds(&f, 16).await;
    let owned = page(&f, OWNER, json!({})).await;
    assert_eq!(owned["worlds"].as_array().expect("World page").len(), 16);
    assert_eq!(owned["worlds"][0]["displayName"], "World a");
    let empty = page(&f, MEMBER, json!({})).await;
    assert_eq!(empty["worlds"], json!([]));
    let cursor = empty["cursor"]
        .as_str()
        .expect("hidden Worlds count against the page limit");
    let next = json!({"cursor":cursor});
    assert_eq!(request(&f, OWNER, next.clone()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        request(&f, MEMBER, json!({"cursor":format!("{cursor}A")})).await.0,
        StatusCode::BAD_REQUEST
    );
    f.reopen().await;
    let last = page(&f, MEMBER, next).await;
    assert_eq!(last["worlds"][0]["did"], WORLD);
    assert!(last.get("cursor").is_none());
}
