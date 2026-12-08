//! The indexer: archive first, then apply, then acknowledge.
//!
//! Tap delivers at least once, per repository in order. Each batch is made
//! durable in the archive before PostgreSQL applies it, and acknowledged to
//! Tap only after both. A crash between the two is repaired on start by
//! applying whatever the archive holds past the last applied segment, so the
//! projections never hold anything the archive doesn't.
//!
//! Public admission matching and public meta Space snapshots are projected
//! after archiving. Lexicon validation remains a separate future stage.

use std::fmt;
use std::sync::Arc;

use motet_log::Seq;
use sqlx::PgPool;

use crate::archive::private::{PrivateArchiveError, PrivateStore, RepoScope, SnapshotHead};
use crate::archive::{Archive, ArchiveError, ArchiveWriter};
use crate::event::Event;
use crate::private_spaces::{access::SpaceGeneration, snapshot::VerifiedSceneRepo};
use crate::projection::{self, ApplyBatch, ProjectionError};

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Projection(#[from] ProjectionError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    PrivateArchive(#[from] PrivateArchiveError),
    #[error("the indexer stopped after a previous incomplete batch")]
    Poisoned,
}

/// The current scope held by an in-process coordinator.
///
/// Keep the mutable generation borrowed until append finishes so the coordinator cannot
/// change it during staging. This says nothing about a remote authority or a
/// separate indexer; neither is serialized by this type.
pub struct PrivateIngestScope<'a> {
    current: &'a mut SpaceGeneration,
    author_repo: &'a str,
}

impl fmt::Debug for PrivateIngestScope<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PrivateIngestScope").finish_non_exhaustive()
    }
}

impl<'a> PrivateIngestScope<'a> {
    #[must_use]
    pub const fn new(current: &'a mut SpaceGeneration, author_repo: &'a str) -> Self {
        Self { current, author_repo }
    }
}

/// The one process indexing into this deployment.
#[derive(Debug)]
pub struct Indexer {
    archive: ArchiveWriter,
    pool: PgPool,
    private: Option<Arc<PrivateStore>>,
    poisoned: bool,
}

impl Indexer {
    /// Opens at the next archive position and catches projections up. The
    /// create-only append fences a rival; opening by itself does not.
    pub async fn start(pool: PgPool, archive: &Archive) -> Result<Self, IndexError> {
        let writer = archive.writer().await?;
        projection::ensure(&pool, archive).await?;
        Ok(Self {
            archive: writer,
            pool,
            private: archive.private_store().cloned(),
            poisoned: false,
        })
    }

    /// Archives and applies one batch. When this returns, the batch may be
    /// acknowledged to Tap.
    pub async fn ingest(&mut self, events: &[Event]) -> Result<Seq, IndexError> {
        if self.poisoned {
            return Err(IndexError::Poisoned);
        }
        // Cancellation or an error after append may leave a durable segment
        // unapplied. Never advance the watermark past it in this process.
        self.poisoned = true;
        let seq = self.archive.append(events).await?;
        let mut conn = self.pool.acquire().await?;
        projection::apply(&mut conn, projection::LIVE, seq, events).await?;
        self.poisoned = false;
        Ok(seq)
    }

    /// Append a snapshot verified for the coordinator's current scope. The
    /// caller must serialize changes to `current` with this operation. The
    /// verifier's generation came from its earlier request, not the peer.
    pub async fn ingest_private(
        &mut self,
        live: PrivateIngestScope<'_>,
        snapshot: &VerifiedSceneRepo,
    ) -> Result<Seq, IndexError> {
        if self.poisoned {
            return Err(IndexError::Poisoned);
        }
        let scope = RepoScope::for_job(live.current, live.author_repo);
        scope.check(snapshot)?;
        let position = self.archive.next();
        let store = self
            .private
            .as_ref()
            .ok_or(ArchiveError::PrivateUnavailable(position))?;
        let baseline = projection::plan_private(&self.pool, &scope, snapshot).await?;
        let head = SnapshotHead::verified(snapshot)?;
        if let Some((seq, previous)) = &baseline.head {
            if previous == &head {
                return Ok(*seq);
            }
            if previous.rev >= head.rev {
                return Err(PrivateArchiveError::Revision.into());
            }
        }
        let stage = store.stage_delta(position, &baseline, snapshot).await?;
        let locator = stage.locator();
        self.poisoned = true;
        let seq = match self.archive.append_private(locator).await {
            Ok(seq) => seq,
            Err(error) => {
                // The exact locator may already be canonical. Only a known
                // rejected append permits discarding its private dependencies.
                if matches!(error, ArchiveError::Fenced(_) | ArchiveError::NotWritten) {
                    store.abandon(stage).await;
                }
                return Err(error.into());
            }
        };
        let (scope, evidence) = store.read_evidence(seq, locator).await?;
        let mut conn = self.pool.acquire().await?;
        projection::apply_batch(
            &mut conn,
            projection::LIVE,
            seq,
            ApplyBatch::Private(&scope, &evidence, locator),
        )
        .await?;
        self.poisoned = false;
        Ok(seq)
    }
}
