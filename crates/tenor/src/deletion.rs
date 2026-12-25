//! Delete a World and what the tenor stores for it.
//!
//! One operation takes the World out of service: its identity, keys, repo head,
//! Spaces and rules go together, and the firehose reports the account deleted.
//! What remains is unreachable. A resumable purge removes it in small batches,
//! so a large World cannot hold up the shard's one writer.
//!
//! The segments already in the shard log keep earlier copies, as do backups.

use std::sync::Arc;

use atproto_record::datetime::Datetime;
use axum::http::StatusCode;
use bytes::Bytes;
use motet_lexicons::at_motet_pilot_play_deleteworld::{DeleteWorldInput, DeleteWorldOutput, NSID};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};

use crate::authorization::Actor;
use crate::event::{Event, Sequenced};
use crate::identity::{self, Hosting, IdentityError};
use crate::keys::Purpose;
use crate::shard::{Handle, Op, SubmitError, Txn, TxnError};
use crate::spaces::{self, SpaceError, SpaceInfo};
use crate::store::{Reader, keys};
use crate::world::WorldInfo;
use crate::{publication, spaces::credentials, spaces::notify};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4 * 1024,
};

/// Rows removed or events rewritten by one purge operation.
const PURGE_LIMIT: usize = 256;

/// What outlives the World. It answers a repeated request and keeps the
/// address from being taken over by someone else.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tombstone {
    owner: Did,
    deleted_at: String,
}

/// The purge's position in the shard's firehose history.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Progress {
    next_event: u64,
}

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    hosting: &Arc<Hosting>,
) -> Service<S> {
    let shard = shard.clone();
    let hosting = Arc::clone(hosting);
    service.method(METHOD, move |_, caller, input| {
        let shard = shard.clone();
        let hosting = Arc::clone(&hosting);
        async move {
            let request: DeleteWorldInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            if !input.params.is_empty() || !request.extra.is_empty() {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(request.world)).map_err(|_| forbidden())?;
            let operator = hosting.is_operator(&actor.member);
            let world = actor.world.to_string();
            shard
                .run(DeleteWorld { actor, operator })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(|error| match error {
                    IdentityError::Space(SpaceError::NotAuthorized) => forbidden(),
                    error => {
                        tracing::error!(%error, "World deletion failed");
                        XrpcError::Internal
                    }
                })?;
            Ok(crate::api::no_store(DeleteWorldOutput {
                world,
                extra: serde_json::Map::new(),
            }))
        }
    })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid World deletion".into())
}

fn forbidden() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "Forbidden",
        message: "World deletion not allowed".into(),
    }
}

async fn tombstone(txn: &Txn<'_>, world: &Did) -> Result<Option<Tombstone>, IdentityError> {
    txn.get(&keys::world_tombstone(world))
        .await?
        .map(|raw| serde_json::from_slice(&raw).map_err(Into::into))
        .transpose()
}

pub(crate) async fn is_deleted(reader: &Reader, world: &Did) -> Result<bool, SpaceError> {
    Ok(reader.get(&keys::world_tombstone(world)).await?.is_some())
}

/// Old links still name a deleted World. Only its owner may use the address again.
pub(crate) async fn handle_taken(txn: &Txn<'_>, handle: &str, owner: &Did) -> Result<bool, IdentityError> {
    let Some(raw) = txn.get(&keys::handle(handle)).await? else {
        return Ok(false);
    };
    let world = Did::new(std::str::from_utf8(&raw).map_err(|_| IdentityError::Inconsistent)?);
    Ok(tombstone(txn, &world).await?.is_none_or(|left| left.owner != *owner))
}

struct DeleteWorld {
    actor: Actor,
    operator: bool,
}

impl Op for DeleteWorld {
    type Output = ();
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), IdentityError> {
        let Self { actor, operator } = self;
        actor.consume(txn).await?;
        let world = &actor.world;
        // Grants and settings may be the broken part. Only the recorded owner matters.
        let allowed = |owner: &Did| operator || *owner == actor.member;
        let Some(raw) = txn.get(&keys::world_info(world)).await? else {
            return match tombstone(txn, world).await? {
                Some(left) if allowed(&left.owner) => Ok(()),
                _ => Err(SpaceError::NotAuthorized.into()),
            };
        };
        let info: WorldInfo = serde_json::from_slice(&raw)?;
        if info.did != *world || !allowed(&info.owner) {
            return Err(SpaceError::NotAuthorized.into());
        }
        retire(txn, info).await
    }
}

async fn retire(txn: &mut Txn<'_>, info: WorldInfo) -> Result<(), IdentityError> {
    let world = &info.did;
    // Every access check starts from one of these rows.
    txn.delete(keys::world_info(world));
    txn.delete(keys::world_archive(world));
    txn.delete(keys::repo_head(world));
    let inventory = txn.scan(&keys::space_inventory(world), usize::MAX).await?;
    for (key, value) in &inventory {
        let mut space: SpaceInfo = spaces::decode(value)?;
        space.deleted = true;
        txn.put(key.to_vec(), spaces::encode(&space)?);
    }
    // This also revokes what the World's members hold for other Worlds' Spaces.
    credentials::reconcile(txn, world).await?;
    for (key, _) in inventory {
        txn.delete(key.to_vec());
    }
    // The workers would otherwise retry work whose World and keys are gone.
    publication::discard(txn, world).await?;
    notify::discard(txn, world).await?;
    for purpose in [Purpose::Signing, Purpose::Kem, Purpose::Rotation] {
        txn.delete(keys::sealed_key(world, purpose));
    }
    identity::forget_reservation(txn, &info.owner, world).await?;
    txn.end_world(world.clone()).map_err(|_| IdentityError::Inconsistent)?;

    let deleted_at = Datetime::now().into_string();
    txn.emit(deleted_event(world, &deleted_at));
    txn.put(
        keys::world_purge(world),
        serde_json::to_vec(&Progress::default())?.into(),
    );
    txn.put(
        keys::world_tombstone(world),
        serde_json::to_vec(&Tombstone {
            owner: info.owner,
            deleted_at,
        })?
        .into(),
    );
    Ok(())
}

fn deleted_event(world: &Did, time: &str) -> Event {
    Event::Account {
        did: world.clone(),
        active: false,
        status: Some("deleted".into()),
        time: time.into(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PurgeError {
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error(transparent)]
    Submit(#[from] SubmitError),
}

/// Finish every deletion that has started, including before a restart.
pub async fn purge_deleted(handle: &Handle) -> Result<(), PurgeError> {
    // Read committed jobs only: the events of the deletion itself are numbered by then.
    let jobs = handle
        .reader()
        .scan(keys::WORLD_PURGES, None, PURGE_LIMIT)
        .await
        .map_err(IdentityError::from)?;
    for (key, _) in jobs {
        let world = key
            .strip_prefix(keys::WORLD_PURGES)
            .and_then(|did| std::str::from_utf8(did).ok())
            .map(Did::new)
            .ok_or(IdentityError::Inconsistent)?;
        while handle.run(Purge { world: world.clone() }).await?? {}
        tracing::info!(%world, "deleted World purged");
    }
    Ok(())
}

/// One bounded step. Returns whether more remains.
struct Purge {
    world: Did,
}

impl Op for Purge {
    type Output = bool;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<bool, IdentityError> {
        let world = &self.world;
        let job = keys::world_purge(world);
        let Some(raw) = txn.get(&job).await? else {
            return Ok(false);
        };
        let progress: Progress = serde_json::from_slice(&raw)?;
        let left = tombstone(txn, world).await?.ok_or(IdentityError::Inconsistent)?;
        if remove_rows(txn, world).await? {
            return Ok(true);
        }
        if let Some(next_event) = redact_events(txn, world, &left.deleted_at, progress.next_event).await? {
            txn.put(job, serde_json::to_vec(&Progress { next_event })?.into());
            return Ok(true);
        }
        // Last, so nothing treats a half-purged private World as public.
        txn.delete(keys::members_only_scenes(world));
        txn.delete(job);
        Ok(false)
    }
}

async fn remove_rows(txn: &mut Txn<'_>, world: &Did) -> Result<bool, TxnError> {
    let mut remaining = PURGE_LIMIT;
    for prefix in keys::world_rows(world) {
        for (key, value) in txn.scan(&prefix, remaining).await? {
            // Receipts are stored by position. Only the operation names the World.
            if let Some(receipt) = keys::operation_publication(&key, &value) {
                txn.delete(receipt);
            }
            txn.delete(key.into());
            remaining -= 1;
        }
        if remaining == 0 {
            return Ok(true);
        }
    }
    Ok(remaining < PURGE_LIMIT)
}

/// Replace the World's stored commits. Removing them would leave a gap that
/// firehose consumers must treat as lost history.
async fn redact_events(
    txn: &mut Txn<'_>,
    world: &Did,
    deleted_at: &str,
    from: u64,
) -> Result<Option<u64>, IdentityError> {
    let after = from.checked_sub(1).map(keys::event);
    let page = txn.scan_after(keys::EVENTS, after.as_deref(), PURGE_LIMIT).await?;
    let mut next = None;
    for (key, value) in page {
        let stored: Sequenced = serde_json::from_slice(&value)?;
        next = Some(stored.seq + 1);
        if stored.event.did() == world {
            let redacted = Sequenced {
                seq: stored.seq,
                event: deleted_event(world, deleted_at),
            };
            txn.put(key.into(), Bytes::from(serde_json::to_vec(&redacted)?));
        }
    }
    Ok(next)
}
