//! Resolve only genuinely empty member scenes in a controlled runtime.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};

use super::scene::stage_parsed_page;
use super::{Client, ReaderError, SceneError, SceneSelection};
use crate::archive::private::{PrivateArchiveError, PrivateStore, SnapshotHead};
use crate::auth::store::SessionRef;
use crate::indexer::{IndexError, Indexer, PrivateIngestScope};
use crate::private_spaces::access::SpaceGeneration;
use crate::private_spaces::snapshot::VerifiedSceneRepo;
use crate::projection::private_scene::{self, EmptyPlan};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
const WRITER_WAIT: Duration = Duration::from_secs(2);

/// The verified empty-scene reader's result; no error is an empty page.
#[derive(Debug, thiserror::Error)]
pub enum EmptySceneError {
    #[error(transparent)]
    Reader(#[from] ReaderError),
    #[error(transparent)]
    Page(#[from] SceneError),
    #[error("this scene has recorded decisions and cannot be served by the empty-scene reader")]
    NotServiceable,
    #[error("the verified World snapshot is no longer current")]
    Stale,
    #[error("the private scene is temporarily unavailable")]
    Unavailable,
}

/// Runtime for one local coordinator. Construct once, using the existing
/// Indexer opened against the same protected archive, not a second writer.
pub struct EmptySceneRuntime {
    pool: PgPool,
    store: Arc<PrivateStore>,
    indexer: Arc<Mutex<Indexer>>,
    slots: Arc<Semaphore>,
}

impl fmt::Debug for EmptySceneRuntime {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("EmptySceneRuntime").finish_non_exhaustive()
    }
}

impl EmptySceneRuntime {
    #[must_use]
    pub fn new(pool: PgPool, restricted_store: Arc<PrivateStore>, indexer: Arc<Mutex<Indexer>>) -> Self {
        Self {
            pool,
            store: restricted_store,
            indexer,
            slots: Arc::new(Semaphore::new(1)),
        }
    }

    /// Run one explicit same-session request. The selection identifies a scene,
    /// not a trusted reader verdict or head; both are obtained here.
    pub async fn read(
        &self,
        client: &Client<'_>,
        session: &SessionRef,
        selection: SceneSelection,
    ) -> Result<Vec<u8>, EmptySceneError> {
        let slot = Arc::clone(&self.slots)
            .try_acquire_owned()
            .map_err(|_| EmptySceneError::Unavailable)?;
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            let reader = client.begin_selected_reader(session, &selection).await?;
            let snapshot = reader.world_snapshot().await?;
            let commit = snapshot.commit().clone();
            let head = SnapshotHead::verified(&snapshot).map_err(|_| EmptySceneError::Unavailable)?;
            reader.recheck_world_snapshot(&commit).await?;
            let audience = reader.audience().clone();
            let _slot = self.append_world(snapshot, audience.clone(), slot).await?;
            let body = self.empty_body(&audience, &head).await?;
            let staged = stage_parsed_page(reader, &self.store, body, Vec::new(), None).await?;
            let released = staged.release_world_snapshot(&commit).await?;
            self.empty_body(&audience, &head).await?;
            Ok(released)
        })
        .await
        .map_err(|_| EmptySceneError::Unavailable)?
    }

    async fn append_world(
        &self,
        snapshot: VerifiedSceneRepo,
        mut audience: SpaceGeneration,
        slot: OwnedSemaphorePermit,
    ) -> Result<OwnedSemaphorePermit, EmptySceneError> {
        let mut writer = tokio::time::timeout(WRITER_WAIT, Arc::clone(&self.indexer).lock_owned())
            .await
            .map_err(|_| EmptySceneError::Unavailable)?;
        let world = audience.space.authority.clone();
        // The indexer compares the scoped local head under this guard before
        // writing. No local guard can serialize changes at the remote authority.
        // Once started, finish append and apply even if the request disconnects.
        tokio::spawn(async move {
            writer
                .ingest_private(PrivateIngestScope::new(&mut audience, &world), &snapshot)
                .await
                .map_err(|error| match error {
                    IndexError::PrivateArchive(PrivateArchiveError::Revision) => EmptySceneError::Stale,
                    _ => EmptySceneError::Unavailable,
                })?;
            Ok(slot)
        })
        .await
        .map_err(|_| EmptySceneError::Unavailable)?
    }

    async fn empty_body(
        &self,
        audience: &SpaceGeneration,
        head: &SnapshotHead,
    ) -> Result<private_scene::BodyRef, EmptySceneError> {
        match private_scene::plan_empty(&self.pool, audience, head)
            .await
            .map_err(|_| EmptySceneError::Unavailable)?
        {
            EmptyPlan::Current(body) => Ok(body),
            EmptyPlan::Nonempty => Err(EmptySceneError::NotServiceable),
            EmptyPlan::Stale => Err(EmptySceneError::Stale),
        }
    }
}
