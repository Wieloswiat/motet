#[path = "management/converted.rs"]
mod converted;

#[path = "management/lifecycle.rs"]
mod lifecycle;

use atproto_space::space_repo::{Op as RecordOp, OpAction};
use atproto_space::{LtHash, SpaceRepo};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use motet_rules::Did;
use motet_tenor::shard::{Op, Txn};
use motet_tenor::spaces::storage::TxnStorage;
use motet_tenor::{repo, spaces, store::keys};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{Fixture, GM, OWNER, WORLD, response, write};

const METHOD: &str = "at.motet.pilot.play.manageWorld";
const CONFIG: &str = "at.motet.pilot.worldConfig";
const PROFILE: &str = "group.opensocial.profile";

/// Write a pre-limit profile through a real World Space commit. Current
/// validation would reject the record, so this models history directly.
struct LegacyProfileName(String);

impl Op for LegacyProfileName {
    type Output = ();
    type Error = spaces::SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), spaces::SpaceError> {
        let world = Did::new(WORLD);
        let meta = spaces::world_space(&world, spaces::META)?;
        let value = repo::record_from_json(&json!({
            "$type": PROFILE, "displayName": self.0, "joinPolicy": "invite"
        }))?;
        let write = RecordOp {
            action: OpAction::Update,
            collection: PROFILE.into(),
            rkey: "self".into(),
            cid: Some(atproto_dasl::cid::compute_cid(&value).to_string()),
            value: Some(value.to_vec()),
        };
        let repo = SpaceRepo::<_, LtHash>::new(meta, TxnStorage::new(txn, &world));
        let prepared = repo.format_commit(&[write]).await?;
        repo.apply_commit(prepared).await?;
        Ok(())
    }
}

pub(super) fn get() -> Value {
    json!({"action":"get", "world": WORLD})
}

pub(super) fn save(op: &str, settings: &Value) -> Value {
    json!({
        "action":"save", "world": WORLD, "op":op, "revision":settings["revision"],
        "details": {
            "displayName":"The watch", "description":"An old city at night.", "joinPolicy":"invite",
            "config":{"theme":{"preset":"neon"},"rules":"No spoilers."}
        }
    })
}

async fn owner(f: &Fixture, body: Value) -> Value {
    let (status, result) = f.post(METHOD, body, OWNER).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result
}

fn transition(action: &str, op: &str, settings: &Value) -> Value {
    json!({"world":WORLD, "action":action, "op":op, "revision":settings["revision"]})
}

pub(super) async fn archive(f: &Fixture) -> Value {
    let current = owner(f, get()).await;
    owner(f, transition("archive", "archive", &current)).await
}

pub(super) async fn reopen(f: &Fixture, archived: &Value) -> Value {
    owner(f, transition("reopen", "reopen", archived)).await
}

async fn public_config(f: &Fixture) -> (StatusCode, Value) {
    let path = format!("/xrpc/com.atproto.repo.getRecord?repo={WORLD}&collection={CONFIG}&rkey=self");
    let request = Request::get(path).body(Body::empty()).expect("request");
    response(f.router().oneshot(request).await.expect("record response")).await
}

/// The public record must describe the exact live profile. A stale form, a
/// retry after restart or a generic repo deletion must not undo newer edits.
#[tokio::test]
async fn public_edits_bind_profile_and_config_and_replay_only_the_matching_operation() {
    let mut f = Fixture::public().await;
    let initial = owner(&f, get()).await;
    let mut first = save("first", &initial);
    first["details"]["joinPolicy"] = "open".into();
    let saved = owner(&f, first.clone()).await;
    assert_eq!(saved["details"], first["details"]);
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META).expect("meta");
    let profile = spaces::record(f.handle().reader(), &meta, PROFILE, "self")
        .await
        .expect("profile lookup")
        .expect("profile published");
    let record = atproto_dasl::from_slice_to_json(&profile.value).expect("profile");
    assert_eq!(record["description"], saved["details"]["description"]);
    assert_eq!(record["joinPolicy"], "open");
    let (status, published) = public_config(&f).await;
    assert_eq!(status, StatusCode::OK, "{published}");
    assert_eq!(published["value"]["profileCid"], profile.cid);
    assert_eq!(published["value"]["config"], saved["details"]["config"]);
    let delete = json!({"repo":WORLD, "collection":CONFIG, "rkey":"self"});
    assert_eq!(
        f.post("com.atproto.repo.deleteRecord", delete, OWNER).await.0,
        StatusCode::FORBIDDEN
    );

    let mut next = first.clone();
    next["op"] = "second".into();
    next["revision"] = saved["revision"].clone();
    next["details"]["config"]["rules"] = "Play fair.".into();
    let changed = owner(&f, next).await;
    assert_ne!(saved["revision"], changed["revision"]);
    f.reopen().await;
    assert_eq!(owner(&f, first).await, saved);
    for conflict in [save("first", &changed), save("stale", &saved)] {
        assert_eq!(f.post(METHOD, conflict, OWNER).await.0, StatusCode::CONFLICT);
    }
    assert_eq!(owner(&f, get()).await, changed);
    let audit = f.audit().await;
    assert_eq!(audit.len(), 2);
    assert!(audit.iter().all(|row| row["actor"] == OWNER && row["action"] == METHOD));
}

async fn set_owner_scopes(f: &Fixture, scopes: &[&str]) {
    let grants = json!({"grants":[{"role":"owner", "assignable":[], "scopes":scopes}]});
    let mut update = write("group.opensocial.permissions", "self", &grants);
    update.action = OpAction::Update;
    f.admin(vec![update]).await;
}

/// A read token can otherwise be reused as a write. Neither the original
/// creator DID nor a successful receipt replaces a revoked owner grant.
#[tokio::test]
async fn edits_consume_get_tokens_and_recheck_grants_before_replay() {
    let f = Fixture::public().await;
    assert_eq!(f.post(METHOD, get(), GM).await.0, StatusCode::FORBIDDEN);
    let token = f.token(OWNER, WORLD, METHOD);
    let (status, current) = f.post_token(METHOD, get(), &token).await;
    assert_eq!(status, StatusCode::OK);
    let request = save("edit", &current);
    assert_eq!(
        f.post_token(METHOD, request.clone(), &token).await.0,
        StatusCode::FORBIDDEN
    );
    owner(&f, request.clone()).await;
    let before = f.token(OWNER, WORLD, METHOD);
    set_owner_scopes(&f, &["space:*?collection=*", "repo:*"]).await;
    assert_eq!(f.post_token(METHOD, request, &before).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.post(METHOD, get(), OWNER).await.0, StatusCode::FORBIDDEN);
    assert_eq!(f.audit().await.len(), 1);
}

/// Private metadata must not go to public records even in old Worlds with
/// public scenes. A bare repo write must not bypass the audience check.
#[tokio::test]
async fn private_settings_stay_in_private_spaces_even_after_replay() {
    for members_only in [false, true] {
        let mut f = Fixture::with_scene_policy(members_only).await;
        if members_only {
            assert_eq!(f.post(METHOD, get(), OWNER).await.0, StatusCode::FORBIDDEN);
            f.members_play = true;
        }
        let events = f
            .handle()
            .reader()
            .scan(keys::EVENTS, None, usize::MAX)
            .await
            .expect("initial firehose");
        let current = owner(&f, get()).await;
        assert_eq!(current["public"], false);
        assert_eq!(current["membersOnly"], members_only);
        if !members_only {
            // Public players could not see a private archive flag.
            let request = transition("archive", "mixed", &current);
            assert_eq!(f.post(METHOD, request, OWNER).await.0, StatusCode::CONFLICT);
        }
        let mut open = save("open", &current);
        open["details"]["joinPolicy"] = "open".into();
        assert_eq!(f.post(METHOD, open, OWNER).await.0, StatusCode::FORBIDDEN);
        let mut catalog = save("catalog", &current);
        catalog["details"]["config"]["locations"] = json!([{"id":"3jzfcijpj2z2a","name":"The loft"}]);
        assert_eq!(f.post(METHOD, catalog, OWNER).await.0, StatusCode::CONFLICT);
        let request = save("private", &current);
        let saved = owner(&f, request.clone()).await;
        f.reopen().await;
        assert_eq!(owner(&f, get()).await, saved);
        assert_eq!(owner(&f, request).await, saved);
        let gms = spaces::world_space(&Did::new(WORLD), spaces::GMS).expect("GM Space");
        let row = spaces::record(f.handle().reader(), &gms, CONFIG, "self")
            .await
            .expect("settings lookup")
            .expect("private settings saved");
        let record = atproto_dasl::from_slice_to_json(&row.value).expect("GM settings");
        assert_eq!(record["config"], saved["details"]["config"]);
        let publish = json!({"repo":WORLD, "collection":CONFIG, "rkey":"self", "record":record});
        assert_eq!(
            f.post("com.atproto.repo.putRecord", publish, OWNER).await.0,
            StatusCode::FORBIDDEN
        );
        assert!(!public_config(&f).await.0.is_success());
        assert_eq!(
            f.handle()
                .reader()
                .scan(keys::EVENTS, None, usize::MAX)
                .await
                .expect("final firehose"),
            events
        );
    }
}

async fn set_public(f: &Fixture) -> (StatusCode, Value) {
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META).expect("meta");
    let access = "group.opensocial.access";
    let row = spaces::record(f.handle().reader(), &meta, access, "self")
        .await
        .expect("access lookup")
        .expect("access record");
    let mut record = atproto_dasl::from_slice_to_json(&row.value).expect("access");
    record
        .as_object_mut()
        .expect("access record")
        .insert("public".into(), true.into());
    let request = json!({"space":meta.to_string(), "repo":WORLD, "collection":access, "rkey":"self", "record":record});
    f.post("com.atproto.space.putRecord", request, OWNER).await
}

/// Even an unchanged private profile cannot be saved from an old tab after
/// the audience changes. A revision based on profile CID alone would match.
#[tokio::test]
async fn stale_private_edits_cannot_become_public() {
    let f = Fixture::new().await;
    let before = owner(&f, get()).await;
    let (status, reply) = set_public(&f).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(
        f.post(METHOD, save("stale", &before), OWNER).await.0,
        StatusCode::CONFLICT
    );
    let current = owner(&f, get()).await;
    assert_eq!(current["public"], true);
    assert_eq!(current["details"], before["details"]);
    assert!(!public_config(&f).await.0.is_success());
}

/// A legacy client cannot silently erase configuration or circumvent an
/// invitation policy by writing a detached profile or changing Space access.
#[tokio::test]
async fn private_profiles_resist_generic_edits_and_incomplete_saves() {
    let f = Fixture::new().await;
    let first = owner(&f, get()).await;
    let mut profile = save("profile", &first);
    profile["details"]
        .as_object_mut()
        .expect("profile fields")
        .remove("config");
    let saved = owner(&f, profile.clone()).await;
    assert_eq!(owner(&f, profile).await, saved);
    assert!(!set_public(&f).await.0.is_success());
    let meta = spaces::world_space(&Did::new(WORLD), spaces::META).expect("meta");
    let replace = json!({"space":meta.to_string(),"repo":WORLD,"collection":PROFILE,"rkey":"self",
        "record":{"$type":PROFILE,"joinPolicy":"open","displayName":"Open"}});
    assert!(
        !f.post("com.atproto.space.putRecord", replace, OWNER)
            .await
            .0
            .is_success()
    );
    let with_config = owner(&f, save("customize", &saved)).await;
    let mut omitted = save("omit", &with_config);
    omitted["details"]
        .as_object_mut()
        .expect("edit fields")
        .remove("config");
    assert_eq!(f.post(METHOD, omitted, OWNER).await.0, StatusCode::CONFLICT);
    let mut unknown = save("unknown", &with_config);
    unknown["details"]["config"]["theme"]["css"] = "body { display: none; }".into();
    assert_eq!(f.post(METHOD, unknown, OWNER).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(owner(&f, get()).await, with_config);
    assert_eq!(f.audit().await.len(), 2);
}

/// Before typed recruitment, writing “open” through the generic profile API
/// did not admit anyone. A later unrelated name change must not enable joins.
#[tokio::test]
async fn a_legacy_profile_requires_owner_opt_in_to_recruitment() {
    let profile = spaces::ProfileInput {
        public: true,
        join_policy: Some("open".into()),
        ..spaces::ProfileInput::default()
    };
    let f = Fixture::with_profile(false, profile).await;
    let current = owner(&f, get()).await;
    let mut details = current["details"].clone();
    details["displayName"] = "The watch".into();
    let rename = json!({"action":"save", "world":WORLD, "op":"rename", "details":details,
        "revision":current["revision"]});
    let saved = owner(&f, rename).await;
    let (status, terms) = f
        .post(
            "at.motet.pilot.play.applications",
            json!({"world":WORLD, "action":"status"}),
            super::STRANGER,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{terms}");
    let join = json!({"world":WORLD, "action":"join", "op":"join", "revision":terms["revision"]});
    let (status, reply) = f.post("at.motet.pilot.play.applications", join, super::STRANGER).await;
    assert_eq!(status, StatusCode::CONFLICT, "{reply}");
    assert_eq!(saved["details"]["joinPolicy"], "invite");
}

/// A legacy World can contain a name longer than the current limit. The owner
/// can still open settings, but must shorten the name to save or archive.
#[tokio::test]
async fn legacy_overlong_profile_name_is_readable_but_not_resaved() {
    let legacy_name = "The Long Watch ".repeat(6);
    let profile = spaces::ProfileInput {
        public: true,
        ..spaces::ProfileInput::default()
    };
    let f = Fixture::with_profile(false, profile).await;
    f.handle()
        .run(LegacyProfileName(legacy_name.clone()))
        .await
        .expect("legacy profile update reaches writer")
        .expect("legacy profile commits");
    let current = owner(&f, get()).await;
    assert_eq!(current["details"]["displayName"], legacy_name);
    assert!(current["details"].get("config").is_none());
    let archive = transition("archive", "too-long", &current);
    assert_eq!(f.post(METHOD, archive, OWNER).await.0, StatusCode::CONFLICT);
    let unchanged = json!({
        "action":"save", "world":WORLD, "op":"unchanged", "revision":current["revision"],
        "details":current["details"]
    });
    assert_eq!(
        f.post(METHOD, unchanged.clone(), OWNER).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(owner(&f, get()).await, current);
    let mut shortened = unchanged;
    shortened["op"] = "shorten".into();
    shortened["details"]["displayName"] = "The Long Watch".into();
    let saved = owner(&f, shortened).await;
    assert_eq!(saved["details"]["displayName"], "The Long Watch");
}

/// Archiving cannot invalidate a previously opened scene or its retry. Checking
/// the catalog before the receipt would strand an opener after a lost response.
#[tokio::test]
async fn archived_places_keep_old_scenes_but_refuse_new_assignments() {
    let mut f = Fixture::public().await;
    let mut edit = save("catalog", &owner(&f, get()).await);
    let location = "3jzfcijpj2z2a";
    let arc = "3jzfcijpj2z2b";
    edit["details"]["config"]["locations"] = json!([{"id":location,"name":"The Gate"}]);
    edit["details"]["config"]["arcs"] = json!([{"id":arc,"name":"Night watch"}]);
    let configured = owner(&f, edit.clone()).await;
    for (field, id) in [("arc", location), ("location", arc)] {
        let mut swapped = json!({"world":WORLD,"op":format!("wrong-{field}"),"title":"Swapped"});
        swapped[field] = id.into();
        assert_eq!(f.post(super::OPEN, swapped, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let create = json!({"world":WORLD, "op":"open", "title":"Dawn", "location":location, "arc":arc});
    let (status, opened) = f.post(super::OPEN, create.clone(), OWNER).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    edit["revision"] = configured["revision"].clone();
    edit["op"] = "archive".into();
    for key in ["locations", "arcs"] {
        edit["details"]["config"][key][0]["archived"] = true.into();
    }
    let archived = owner(&f, edit).await;
    f.reopen().await;
    assert_eq!(
        f.post(super::OPEN, create, OWNER).await,
        (StatusCode::OK, opened.clone())
    );
    let record = f.get_scene(opened["scene"].as_str().expect("opened scene key")).await;
    assert_eq!(record["value"]["location"], location);
    assert_eq!(record["value"]["arc"], arc);
    for (field, id) in [("location", location), ("arc", arc)] {
        let mut fresh = json!({"world":WORLD,"op":field,"title":"Dusk"});
        fresh[field] = id.into();
        assert_eq!(f.post(super::OPEN, fresh, OWNER).await.0, StatusCode::BAD_REQUEST);
    }
    let drop_places = save("forget", &archived);
    assert_eq!(f.post(METHOD, drop_places, OWNER).await.0, StatusCode::CONFLICT);
    assert_eq!(owner(&f, get()).await, archived);
}
