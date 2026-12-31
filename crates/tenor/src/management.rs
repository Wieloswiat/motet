//! The group profile and Motet settings change together. An editor can never
//! choose their audience or move private settings into the public repo.

mod converted;

pub(crate) use converted::{conversion_ready, stage_conversion};

use atproto_dasl::Cid;
use atproto_oauth::scopes::{RepoAction, SpaceAction};
use atproto_space::{SpaceUri, space_repo::OpAction};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_play_manageworld::{ManageWorldInput, NSID};
use motet_lexicons::at_motet_pilot_worldconfig::WorldConfig;
use motet_lexicons::at_motet_pilot_worlddefs::{Config, Details, Settings};
use motet_lexicons::group_opensocial_declaration::Declaration;
use motet_lexicons::group_opensocial_permissions::Permissions;
use motet_lexicons::group_opensocial_profile::Profile;
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::{Actor, Policy, require_active_world};
use crate::repo;
use crate::shard::{Handle, Op, Txn};
use crate::spaces::{self, AccessRecord, SpaceError, SpaceWrite};
use crate::store::keys;
use crate::world::{self, SceneReadPolicy};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 128 * 1024,
};

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    members_play: bool,
) -> Service<S> {
    let shard = shard.clone();
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            let request: ManageWorldInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.valid() {
                return Err(invalid());
            }
            let save = match (request.action.as_str(), request.op, request.revision, request.details) {
                ("get", None, None, None) => None,
                ("save", Some(op), Some(revision), Some(details)) => Some(Save {
                    op,
                    revision,
                    change: Change::Edit(Box::new(details)),
                }),
                ("archive", Some(op), Some(revision), None) => Some(Save {
                    op,
                    revision,
                    change: Change::SetArchived(true),
                }),
                ("reopen", Some(op), Some(revision), None) => Some(Save {
                    op,
                    revision,
                    change: Change::SetArchived(false),
                }),
                _ => return Err(invalid()),
            };
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(error)?;
            let settings = shard
                .run(Manage {
                    actor,
                    save,
                    members_play,
                })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(settings))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid World settings".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "World management not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "World settings changed".into(),
        },
        SpaceError::Repo(repo::RepoError::InvalidRecord(_)) => invalid(),
        _ => XrpcError::Internal,
    }
}

struct Manage {
    actor: Actor,
    save: Option<Save>,
    members_play: bool,
}

struct Save {
    op: String,
    revision: String,
    change: Change,
}

// Save receipts already hash the bare details object. A boolean target keeps
// those digests valid and identifies a transition even after later edits.
#[derive(Serialize)]
#[serde(untagged)]
enum Change {
    Edit(Box<Details>),
    SetArchived(bool),
}

impl Op for Manage {
    type Output = Settings;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Settings, SpaceError> {
        let actor = self.actor;
        let world = &actor.world;
        // All actions share a method. A token used to read could otherwise
        // be spent again with a different body to overwrite the profile.
        actor.consume(txn).await?;
        let info = require_active_world(txn, world).await?;
        if actor.member != info.owner {
            return Err(SpaceError::NotAuthorized);
        }
        let meta = spaces::world_space(world, spaces::META)?;
        let policy = owner_policy(txn, &info, &meta).await?;
        let snapshot = Snapshot::read(txn, world, &meta)
            .await?
            .ok_or(SpaceError::NotAuthorized)?;
        if snapshot.settings.members_only && !self.members_play {
            return Err(SpaceError::NotAuthorized);
        }
        if snapshot.signed.is_none() {
            crate::member_overview::require_directory(txn, &actor).await?;
        }
        match self.save {
            None => Ok(snapshot.settings),
            // The previous and replacement themes can each contain all editor controls.
            Some(save) => Box::pin(save.apply(txn, &actor, &policy, &meta, snapshot)).await,
        }
    }
}

async fn owner_policy(txn: &Txn<'_>, info: &world::WorldInfo, meta: &SpaceUri) -> Result<Policy, SpaceError> {
    let world = &info.did;
    let members = spaces::world_space(world, spaces::MEMBERS)?;
    let permissions = spaces::record_txn(txn, &members, Permissions::NSID, "self")
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    let policy = Policy::owner(txn, info, &spaces::record_value(&permissions)?).await?;
    policy.rpc(NSID)?;
    policy.space(meta, None, SpaceAction::Read)?;
    policy.space(&spaces::world_space(world, spaces::GMS)?, None, SpaceAction::Read)?;
    Ok(policy)
}

/// Generic edits cannot detach a configured profile from the record that
/// authenticates its recruitment policy, even for an owner with wildcard grants.
pub(crate) async fn check_profile_write(txn: &Txn<'_>, space: &SpaceUri) -> Result<(), SpaceError> {
    if space.space_type.as_str() != spaces::META {
        return Ok(());
    }
    if configured(txn, &Did::new(&space.space_did)).await? {
        return Err(SpaceError::NotAuthorized);
    }
    Ok(())
}

/// Legacy Worlds have no config and keep their original invitation rules.
pub(crate) async fn configured(txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
    let gms = spaces::world_space(world, spaces::GMS)?;
    let public = keys::repo_record(world, WorldConfig::NSID, "self");
    let private = keys::space_record(world, &gms, WorldConfig::NSID, "self");
    Ok(txn.get(&public).await?.is_some()
        || txn.get(&private).await?.is_some()
        || txn.get(&keys::converted_settings(world)).await?.is_some())
}

/// The initial audience is part of creation. Once configured, flipping the
/// public flag could publish private text or strand one half of the settings.
pub(crate) async fn check_meta_access(
    txn: &Txn<'_>,
    space: &SpaceUri,
    access: &AccessRecord,
) -> Result<(), SpaceError> {
    if space.space_type.as_str() != spaces::META {
        return Ok(());
    }
    let Some(prior) = spaces::record_txn(txn, space, AccessRecord::NSID, "self").await? else {
        return Ok(());
    };
    let old: AccessRecord = spaces::record_value(&prior)?;
    if old.public.unwrap_or(false) != access.public.unwrap_or(false) {
        if access.public == Some(true)
            && !matches!(
                world::scene_read_policy(txn, &Did::new(&space.space_did)).await?,
                SceneReadPolicy::Public
            )
        {
            return Err(SpaceError::NotAuthorized);
        }
        check_profile_write(txn, space).await?;
    }
    Ok(())
}

/// Internal authority read. Callers must check the audience before exposing settings.
pub(crate) async fn current(txn: &Txn<'_>, world: &Did) -> Result<Settings, SpaceError> {
    available(txn, world).await?.ok_or(SpaceError::NotAuthorized)
}

/// Worlds with public profiles can host private scenes without supporting
/// table settings. Only authorized readers may learn that distinction.
pub(crate) async fn available(txn: &Txn<'_>, world: &Did) -> Result<Option<Settings>, SpaceError> {
    let meta = spaces::world_space(world, spaces::META)?;
    Ok(Snapshot::read(txn, world, &meta)
        .await?
        .map(|snapshot| snapshot.settings))
}

struct Snapshot {
    settings: Settings,
    // A converted World keeps its original public records, but cannot edit them.
    signed: Option<Signed>,
}

struct Signed {
    // Keep unedited group fields, including extensions, on the profile.
    profile: Profile,
    profile_cid: String,
    config_cid: Option<Cid>,
}

impl Snapshot {
    async fn read(txn: &Txn<'_>, world: &Did, meta: &SpaceUri) -> Result<Option<Self>, SpaceError> {
        let gms = spaces::world_space(world, spaces::GMS)?;
        let members = spaces::world_space(world, spaces::MEMBERS)?;
        // A service token proves a member DID but not an approved OAuth client.
        for space in [meta, &gms, &members] {
            let info = spaces::info_txn(txn, space).await?;
            if info.space != *space || info.allowed_clients.is_some() {
                return Err(SpaceError::NotAuthorized);
            }
        }
        let public = spaces::access_txn(txn, meta, None).await?.read;
        let members_only = match world::scene_read_policy(txn, world).await? {
            SceneReadPolicy::Public => false,
            SceneReadPolicy::MembersOnly => true,
            SceneReadPolicy::Closing(_) => return Err(SpaceError::NotAuthorized),
        };
        if spaces::access_txn(txn, &gms, None).await?.read || spaces::access_txn(txn, &members, None).await?.read {
            return Err(SpaceError::NotAuthorized);
        }
        let declaration = public_record::<Declaration>(txn, world).await?;
        if public != declaration.is_some() || declaration.is_some_and(|(_, record)| record.meta != meta.to_string()) {
            return Err(SpaceError::Conflict);
        }
        if let Some(settings) = converted::read(txn, world, public, members_only).await? {
            return Ok(Some(Self { settings, signed: None }));
        }
        let row = spaces::record_txn(txn, meta, Profile::NSID, "self")
            .await?
            .ok_or(SpaceError::Conflict)?;
        let mut profile: Profile = spaces::record_value(&row)?;
        if public && members_only {
            return Ok(None);
        }
        let stored = public_record::<WorldConfig>(txn, world).await?;
        let private = spaces::record_txn(txn, &gms, WorldConfig::NSID, "self").await?;
        // A visibility change is not a request to migrate or erase the other copy.
        let stored = match (public, stored, private) {
            (true, stored, None) => stored,
            (false, None, None) => None,
            (false, None, Some(record)) => Some((
                record.cid.parse().map_err(|_| SpaceError::Conflict)?,
                spaces::record_value(&record)?,
            )),
            _ => return Err(SpaceError::Conflict),
        };
        let (config_cid, config) = match stored {
            None => (None, None),
            Some((cid, value)) => {
                if value.profile_cid != row.cid || value.extra.keys().any(|key| key != "$type") {
                    return Err(SpaceError::Conflict);
                }
                (Some(cid), Some(value.config))
            }
        };
        // The marker guards other writes without reading a whole theme. Never
        // accept a settings snapshot that disagrees with that guard.
        if config.as_ref().and_then(|c| c.archived) != world::archived(txn, world).await?.then_some(true) {
            return Err(SpaceError::Conflict);
        }
        // A legacy profile never opted in to automatic joins. Saving a new
        // theme must not activate a policy written through the generic API.
        if config.is_none() && profile.join_policy != "invite" {
            profile.join_policy = "invite".into();
        }
        let details = Details {
            display_name: std::mem::take(&mut profile.display_name),
            description: profile.description.take(),
            join_policy: std::mem::take(&mut profile.join_policy),
            config,
            extra: serde_json::Map::new(),
        };
        if !details.readable() || (!public && details.join_policy != "invite") {
            return Err(SpaceError::Conflict);
        }
        // Include the meta commit, not just CIDs: restoring old bytes or
        // changing visibility twice must not revive an old editor's revision.
        let rev = spaces::storage::current_state_txn(txn, world, meta)
            .await?
            .rev
            .ok_or(SpaceError::Conflict)?;
        let settings = Settings {
            world: world.to_string(),
            public,
            members_only,
            revision: revision(world, public, members_only, &rev, config_cid)?,
            details,
            extra: serde_json::Map::new(),
        };
        Ok(Some(Self {
            settings,
            signed: Some(Signed {
                profile,
                profile_cid: row.cid,
                config_cid,
            }),
        }))
    }
}

fn revision(
    world: &Did,
    public: bool,
    members_only: bool,
    rev: &str,
    config: Option<Cid>,
) -> Result<String, SpaceError> {
    let source = (world, public, members_only, rev, config.map(|cid| cid.to_string()));
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(serde_json::to_vec(&source)?)))
}

async fn public_record<T: Record + serde::de::DeserializeOwned>(
    txn: &Txn<'_>,
    world: &Did,
) -> Result<Option<(Cid, T)>, SpaceError> {
    let Some(index) = txn.get(&keys::repo_record(world, T::NSID, "self")).await? else {
        return Ok(None);
    };
    let cid = Cid::from_bytes(&index).map_err(|_| SpaceError::Conflict)?;
    let block = txn
        .get(&keys::block(world, &index))
        .await?
        .ok_or(SpaceError::Conflict)?;
    let record = atproto_dasl::from_slice(&block).map_err(|_| SpaceError::Conflict)?;
    Ok(Some((cid, record)))
}

// The caller supplies the same values on retry. Do not retain another copy of
// private settings in the receipt, or return an old copy to a different audience.
#[derive(Serialize, Deserialize)]
struct Receipt {
    intent: [u8; 32],
    revision: String,
    update: bool,
}

// Even a retry must still hold the original grant. A retry of the first
// save is a create, despite the record now existing.
fn authorize_write(
    policy: &Policy,
    world: &Did,
    meta: &SpaceUri,
    public: bool,
    update: bool,
) -> Result<(), SpaceError> {
    policy.typed_space(meta, Some(Profile::NSID), SpaceAction::Update)?;
    if public {
        let action = if update { RepoAction::Update } else { RepoAction::Create };
        policy.typed_repo(WorldConfig::NSID, action)?;
    } else {
        let action = if update {
            SpaceAction::Update
        } else {
            SpaceAction::Create
        };
        let gms = spaces::world_space(world, spaces::GMS)?;
        policy.typed_space(&gms, Some(WorldConfig::NSID), action)?;
    }
    Ok(())
}

// Even a profile-only first save needs a matching owner-authored config.
// Later saves clear settings explicitly with an empty object.
fn configuration(details: &mut Details, update: bool) -> Result<&mut Config, SpaceError> {
    if details.config.is_none() && !update {
        details.config = Some(serde_json::from_value(serde_json::json!({}))?);
    }
    details.config.as_mut().ok_or(SpaceError::Conflict)
}

impl Change {
    fn stage(self, txn: &mut Txn<'_>, world: &Did, settings: &mut Settings) -> Result<(), SpaceError> {
        let current = settings.details.config.as_ref();
        let update = current.is_some();
        let archived = current.is_some_and(|config| config.archived == Some(true));
        match self {
            Self::Edit(mut details) => {
                if !settings.public && details.join_policy != "invite" {
                    return Err(SpaceError::NotAuthorized);
                }
                if archived || !configuration(&mut details, update)?.can_replace(current, settings.public) {
                    return Err(SpaceError::Conflict);
                }
                settings.details = *details;
            }
            Self::SetArchived(target) => {
                // Public play cannot see an archive flag stored in the GM Space.
                if target && !settings.public && !settings.members_only {
                    return Err(SpaceError::Conflict);
                }
                // A legacy name may be readable but too long to save with a config.
                if target == archived || !settings.details.valid() {
                    return Err(SpaceError::Conflict);
                }
                configuration(&mut settings.details, update)?.archived = target.then_some(true);
                if target {
                    txn.put(keys::world_archive(world), bytes::Bytes::from_static(b"1"));
                } else {
                    txn.delete(keys::world_archive(world));
                }
            }
        }
        Ok(())
    }
}

impl Save {
    async fn apply(
        self,
        txn: &mut Txn<'_>,
        actor: &Actor,
        policy: &Policy,
        meta: &SpaceUri,
        snapshot: Snapshot,
    ) -> Result<Settings, SpaceError> {
        let world = &actor.world;
        let mut settings = snapshot.settings;
        let sealed = snapshot.signed.is_none();
        let mut key = keys::management_operation(world, &actor.member, &self.op);
        if sealed {
            // Old public IDs remain taken. Never store a new free-form key in cleartext.
            if txn.get(&key).await?.is_some() {
                return Err(SpaceError::Conflict);
            }
            key = keys::converted_settings_operation(world, &actor.member, &self.op);
        }
        let receipt: Option<Receipt> = match txn.get(&key).await? {
            None => None,
            Some(raw) if sealed => Some(spaces::decode(&txn.open_application(&key, &raw)?)?),
            Some(raw) => Some(spaces::decode(&raw)?),
        };
        let update = receipt
            .as_ref()
            .map_or_else(|| settings.details.config.is_some(), |prior| prior.update);
        authorize_write(policy, world, meta, settings.public, update)?;
        if !update && matches!(self.change, Change::SetArchived(true)) {
            // Archiving creates a legacy World’s first config. The owner must
            // also be able to update that record to reopen the World.
            authorize_write(policy, world, meta, settings.public, true)?;
        }
        let intent: [u8; 32] = Sha256::digest(serde_json::to_vec(&(
            settings.public,
            settings.members_only,
            &self.revision,
            &self.change,
        ))?)
        .into();
        if let Some(receipt) = receipt {
            if intent != receipt.intent {
                return Err(SpaceError::Conflict);
            }
            // Edits replay the original save. Lifecycle retries report current
            // settings, even if another tab has since reversed the transition.
            if let Change::Edit(mut details) = self.change {
                configuration(&mut details, update)?;
                settings.revision = receipt.revision;
                settings.details = *details;
            }
            return Ok(settings);
        }
        if settings.revision != self.revision {
            return Err(SpaceError::Conflict);
        }
        let action = match self.change {
            Change::Edit(_) => NSID.into(),
            Change::SetArchived(true) => format!("{NSID}.archive"),
            Change::SetArchived(false) => format!("{NSID}.reopen"),
        };
        self.change.stage(txn, world, &mut settings)?;
        if let Some(signed) = snapshot.signed {
            signed.write(txn, world, meta, &mut settings).await?;
        } else {
            converted::write(txn, world, &mut settings)?;
        }
        actor.audit(txn, &action, &format!("at://{world}")).await?;
        let receipt = Receipt {
            intent,
            revision: settings.revision,
            update,
        };
        let mut encoded = spaces::encode(&receipt)?;
        if sealed {
            encoded = txn.seal_application(&key, &encoded)?.into();
        }
        txn.put(key, encoded);
        settings.revision = receipt.revision;
        Ok(settings)
    }
}

impl Signed {
    async fn write(
        self,
        txn: &mut Txn<'_>,
        world: &Did,
        meta: &SpaceUri,
        settings: &mut Settings,
    ) -> Result<(), SpaceError> {
        let profile = Profile {
            display_name: std::mem::take(&mut settings.details.display_name),
            description: settings.details.description.take(),
            join_policy: std::mem::take(&mut settings.details.join_policy),
            ..self.profile
        };
        let mut write = SpaceWrite::create(Profile::NSID, "self", &profile)?;
        write.action = OpAction::Update;
        write.swap = Some(self.profile_cid);
        let updated = spaces::write_as_world(txn, meta, vec![write]).await?;
        let profile_cid = updated
            .results
            .into_iter()
            .next()
            .and_then(|item| item.cid)
            .ok_or(SpaceError::Conflict)?;
        let record = repo::record_from_json(&serde_json::json!({
            "$type": WorldConfig::NSID, "profileCid": profile_cid, "config": settings.details.config,
        }))?;
        let config_cid = Some(atproto_dasl::cid::compute_cid(&record));
        if config_cid != self.config_cid {
            write_config(txn, world, settings.public, self.config_cid, record).await?;
        }
        settings.revision = revision(
            world,
            settings.public,
            settings.members_only,
            &updated.commit.rev,
            config_cid,
        )?;
        settings.details.display_name = profile.display_name;
        settings.details.description = profile.description;
        settings.details.join_policy = profile.join_policy;
        Ok(())
    }
}

async fn write_config(
    txn: &mut Txn<'_>,
    world: &Did,
    public: bool,
    prior: Option<Cid>,
    record: bytes::Bytes,
) -> Result<(), SpaceError> {
    if public {
        let collection = repo::Nsid::new(WorldConfig::NSID)?;
        let rkey = "self".into();
        let write = match prior {
            None => repo::Write::Create {
                collection,
                rkey,
                record,
            },
            Some(cid) => repo::Write::Update {
                collection,
                rkey,
                record,
                swap: Some(cid),
            },
        };
        repo::commit(txn, world, vec![write], None).await?;
    } else {
        let gms = spaces::world_space(world, spaces::GMS)?;
        let write = SpaceWrite {
            collection: WorldConfig::NSID.into(),
            rkey: "self".into(),
            action: if prior.is_some() {
                OpAction::Update
            } else {
                OpAction::Create
            },
            value: Some(record.into()),
            swap: prior.map(|cid| cid.to_string()),
        };
        spaces::write_as_world(txn, &gms, vec![write]).await?;
    }
    Ok(())
}
