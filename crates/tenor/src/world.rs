//! A hosted World's account metadata and the atomic creation transition.

mod privacy;

use privacy::MEMBERS_ONLY_V1;
pub(crate) use privacy::{Activation, Conversion, SceneReadPolicy, conversion, converted, scene_read_policy};
pub use privacy::{START_CLOSING, StartClosing, StartedClosing};

use atproto_identity::model::Document;
use atproto_identity::plc;
use atproto_record::datetime::Datetime;
use bytes::Bytes;
use motet_rules::Did;
use serde::{Deserialize, Serialize};

use crate::deletion;
use crate::event::Event;
use crate::identity::{self, IdentityError};
use crate::keys::Purpose;
use crate::shard::{Op, Txn, TxnError};
use crate::spaces::{self, ProfileInput, SpaceError};
use crate::store::{Reader, keys};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Active,
}

/// Durable identity facts. The DID document is the accepted PLC genesis,
/// kept alongside the handle so a restart does not need PLC to serve it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldInfo {
    pub did: Did,
    pub handle: String,
    pub owner: Did,
    pub epoch: u32,
    pub status: Status,
    pub created: String,
    pub document: Document,
}

pub async fn get(reader: &Reader, did: &Did) -> Result<Option<WorldInfo>, IdentityError> {
    reader
        .get(&keys::world_info(did))
        .await?
        .map(|raw| serde_json::from_slice(&raw).map_err(Into::into))
        .transpose()
}

/// The owner updates this marker alongside the signed settings. A write needn't
/// decode the full theme, and archiving never changes who can read the World.
pub(crate) async fn archived(txn: &Txn<'_>, world: &Did) -> Result<bool, TxnError> {
    Ok(txn.get(&keys::world_archive(world)).await?.is_some())
}

pub(crate) async fn require_writable(txn: &Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    if archived(txn, world).await? {
        return Err(SpaceError::Conflict);
    }
    Ok(())
}

pub(crate) async fn members_only_scenes(txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
    Ok(matches!(
        scene_read_policy(txn, world).await?,
        SceneReadPolicy::MembersOnly
    ))
}

fn store_identity(txn: &mut Txn<'_>, info: &WorldInfo) -> Result<(), serde_json::Error> {
    txn.put(keys::world_info(&info.did), serde_json::to_vec(info)?.into());
    txn.put(
        keys::handle(&info.handle),
        Bytes::copy_from_slice(info.did.as_str().as_bytes()),
    );
    Ok(())
}

/// Start a fresh members-only World with signed membership and empty scene state.
///
/// The identity caller must supply verified World metadata and install its keys first.
/// Only the opt-in birth operation uses this policy for a newly reserved World.
pub async fn bootstrap_members_only(
    txn: &mut Txn<'_>,
    info: &WorldInfo,
    profile: ProfileInput,
) -> Result<(), SpaceError> {
    let world = &info.did;
    let policy = keys::members_only_scenes(world);
    if txn.world(world).is_some()
        || txn.get(&keys::world_info(world)).await?.is_some()
        || deletion::handle_taken(txn, &info.handle, &info.owner)
            .await
            .map_err(|_| SpaceError::Conflict)?
        || txn.get(&policy).await?.is_some()
    {
        return Err(SpaceError::Conflict);
    }
    txn.begin_world(world.clone(), info.epoch)
        .map_err(|_| SpaceError::Conflict)?;
    store_identity(txn, info)?;
    crate::repo::genesis(txn, world).await?;
    txn.put(policy, Bytes::from_static(MEMBERS_ONLY_V1));
    spaces::bootstrap(txn, world, &info.owner, profile).await
}

pub(crate) async fn require_fresh_members_identity(
    txn: &Txn<'_>,
    world: &Did,
    handle: &str,
    owner: &Did,
) -> Result<(), IdentityError> {
    if txn.world(world).is_some()
        || txn.get(&keys::world_info(world)).await?.is_some()
        || deletion::handle_taken(txn, handle, owner).await?
        || txn.get(&keys::members_only_scenes(world)).await?.is_some()
        || crate::repo::head_txn(txn, world).await?.is_some()
    {
        return Err(IdentityError::Inconsistent);
    }
    for purpose in [Purpose::Signing, Purpose::Kem, Purpose::Rotation] {
        if txn.get(&keys::sealed_key(world, purpose)).await?.is_some() {
            return Err(IdentityError::Inconsistent);
        }
    }
    Ok(())
}

/// Only the identity orchestrator constructs this after reconciling PLC.
#[derive(Debug)]
pub(crate) struct CreateWorld {
    pub(crate) reservation: String,
    pub(crate) did: Did,
    pub(crate) document: Document,
    pub(crate) scene_read: identity::SceneRead,
}

impl Op for CreateWorld {
    type Output = identity::Created;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<identity::Created, IdentityError> {
        let mut reserved = identity::load(txn, &self.reservation).await?;
        let operation = reserved.signed.as_ref().ok_or(IdentityError::Inconsistent)?;
        if reserved.scene_read != self.scene_read
            || plc::Did::from_genesis(operation)?.to_string() != self.did.as_str()
            || self.document.id != self.did.as_str()
            || !self.document.confirms_handle(&reserved.handle)
        {
            return Err(IdentityError::Inconsistent);
        }
        if reserved.created {
            let raw = txn
                .get(&keys::world_info(&self.did))
                .await?
                .ok_or(IdentityError::Inconsistent)?;
            return Ok(identity::Created {
                info: serde_json::from_slice(&raw)?,
                scene_read: reserved.scene_read,
            });
        }
        if txn.get(&keys::world_info(&self.did)).await?.is_some()
            || deletion::handle_taken(txn, &reserved.handle, &reserved.owner).await?
        {
            return Err(IdentityError::Inconsistent);
        }
        if reserved.scene_read == identity::SceneRead::MembersOnly {
            require_fresh_members_identity(txn, &self.did, &reserved.handle, &reserved.owner).await?;
            if txn
                .get(&keys::reserved_key(&self.reservation, Purpose::Rotation))
                .await?
                .is_some()
            {
                return Err(IdentityError::Inconsistent);
            }
        }
        for purpose in [Purpose::Signing, Purpose::Kem] {
            if !txn.adopt_reserved_key(&self.reservation, &self.did, purpose).await? {
                return Err(IdentityError::Inconsistent);
            }
        }
        if reserved.scene_read == identity::SceneRead::Public {
            txn.adopt_reserved_key(&self.reservation, &self.did, Purpose::Rotation)
                .await?;
        }
        let info = WorldInfo {
            did: self.did,
            handle: reserved.handle.clone(),
            owner: reserved.owner.clone(),
            epoch: 1,
            status: Status::Active,
            created: Datetime::now().to_string(),
            document: self.document,
        };
        let profile = crate::spaces::ProfileInput {
            display_name: Some(reserved.name.clone().unwrap_or_else(|| info.handle.clone())),
            public: matches!(reserved.visibility, identity::Visibility::Public),
            ..crate::spaces::ProfileInput::default()
        };
        match reserved.scene_read {
            identity::SceneRead::Public => {
                store_identity(txn, &info)?;
                txn.begin_world(info.did.clone(), info.epoch)
                    .map_err(|_| IdentityError::Inconsistent)?;
                crate::repo::genesis(txn, &info.did).await?;
                crate::spaces::bootstrap(txn, &info.did, &info.owner, profile).await?;
            }
            identity::SceneRead::MembersOnly => bootstrap_members_only(txn, &info, profile).await?,
        }
        txn.delete(keys::reserved_handle(&info.handle));
        reserved.created = true;
        reserved.save(txn, &self.reservation)?;
        txn.emit(Event::Identity {
            did: info.did.clone(),
            handle: Some(info.handle.clone()),
            time: info.created.clone(),
        });
        txn.emit(Event::Account {
            did: info.did.clone(),
            active: true,
            status: None,
            time: info.created.clone(),
        });
        Ok(identity::Created {
            info,
            scene_read: reserved.scene_read,
        })
    }
}
