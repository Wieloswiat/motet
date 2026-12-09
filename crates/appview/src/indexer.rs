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

use crate::archive::private::{PrivateArchiveError, PrivateStore, RecordPin, RepoScope, SnapshotHead, StagedSnapshot};
use crate::archive::{Archive, ArchiveError, ArchiveWriter};
use crate::event::Event;
use crate::private_spaces::{access::SpaceGeneration, snapshot::VerifiedSceneRepo};
use crate::projection::{self, ApplyBatch, ProjectionError, RetentionPlan};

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

const RETENTION_ATTEMPTS: u8 = 16;

/// One coordinated refresh may check at most this many exact admissions.
/// A new retention checks at most 513 World decision rows in each of planning and apply.
#[derive(Debug)]
pub struct AuthorRetentionBudget(u8);

impl Default for AuthorRetentionBudget {
    fn default() -> Self {
        Self(RETENTION_ATTEMPTS)
    }
}

impl AuthorRetentionBudget {
    fn charge(&mut self) -> Result<(), PrivateArchiveError> {
        self.0 = self.0.checked_sub(1).ok_or(PrivateArchiveError::Limit)?;
        Ok(())
    }
}

enum PrivateFormat {
    Legacy,
    Selective,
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

    /// Append a complete verified snapshot for the coordinator's current scope.
    /// Author snapshots are evidence-only, even for already admitted posts.
    pub async fn ingest_private(
        &mut self,
        live: PrivateIngestScope<'_>,
        snapshot: &VerifiedSceneRepo,
    ) -> Result<Seq, IndexError> {
        let scope = RepoScope::for_job(live.current, live.author_repo);
        let format = if scope.repo == scope.space.authority {
            PrivateFormat::Legacy
        } else {
            PrivateFormat::Selective
        };
        self.ingest_protected(scope, snapshot, format).await
    }

    #[cfg(test)]
    pub(crate) async fn ingest_v2_fixture(
        &mut self,
        live: PrivateIngestScope<'_>,
        snapshot: &VerifiedSceneRepo,
    ) -> Result<Seq, IndexError> {
        let scope = RepoScope::for_job(live.current, live.author_repo);
        self.ingest_protected(scope, snapshot, PrivateFormat::Legacy).await
    }

    async fn ingest_protected(
        &mut self,
        scope: RepoScope,
        snapshot: &VerifiedSceneRepo,
        format: PrivateFormat,
    ) -> Result<Seq, IndexError> {
        let store = self.protected_store()?;
        scope.check(snapshot)?;
        let baseline = match format {
            PrivateFormat::Legacy => projection::plan_private(&self.pool, &scope, snapshot).await?,
            PrivateFormat::Selective => projection::plan_author_snapshot(&self.pool, &scope).await?,
        };
        let head = SnapshotHead::verified(snapshot)?;
        if let Some((seq, previous)) = &baseline.head {
            if previous == &head {
                return Ok(*seq);
            }
            if previous.rev >= head.rev {
                return Err(PrivateArchiveError::Revision.into());
            }
        }
        let position = self.archive.next();
        let stage = match format {
            PrivateFormat::Legacy => store.stage_delta(position, &baseline, snapshot).await?,
            PrivateFormat::Selective => store.stage_author_snapshot(position, &baseline, snapshot, head).await?,
        };
        self.commit_private(&store, stage, format).await
    }

    /// Materialize only the requested exact current author pin and only with a
    /// definite admission at the current archived World head. The coordinator
    /// must keep one shared budget per refresh and recheck the remote generation.
    pub async fn retain_private_author(
        &mut self,
        live: PrivateIngestScope<'_>,
        snapshot: &VerifiedSceneRepo,
        rkey: &str,
        cid: &str,
        budget: &mut AuthorRetentionBudget,
    ) -> Result<Seq, IndexError> {
        budget.charge()?;
        let store = self.protected_store()?;
        let scope = RepoScope::for_job(live.current, live.author_repo);
        scope.check(snapshot)?;
        let pin = RecordPin::from_record(snapshot.author_post(rkey).ok_or(PrivateArchiveError::Retention)?);
        if pin.cid != cid {
            return Err(PrivateArchiveError::Retention.into());
        }
        let head = SnapshotHead::verified(snapshot)?;
        let plan = projection::plan_retention(&self.pool, &scope, pin.clone(), &head).await?;
        match plan {
            RetentionPlan::Already { seq, locator } => {
                // Lost or damaged retained bytes do not become eligible for repair.
                store.read_payload(&scope, &pin, locator).await?;
                Ok(seq)
            }
            RetentionPlan::New(permit) => {
                let stage = store.stage_retention(self.archive.next(), *permit, snapshot).await?;
                self.commit_private(&store, stage, PrivateFormat::Selective).await
            }
        }
    }

    fn protected_store(&self) -> Result<Arc<PrivateStore>, IndexError> {
        if self.poisoned {
            return Err(IndexError::Poisoned);
        }
        self.private
            .clone()
            .ok_or_else(|| ArchiveError::PrivateUnavailable(self.archive.next()).into())
    }

    async fn commit_private(
        &mut self,
        store: &PrivateStore,
        stage: StagedSnapshot,
        format: PrivateFormat,
    ) -> Result<Seq, IndexError> {
        let locator = stage.locator();
        self.poisoned = true;
        let appended = match format {
            PrivateFormat::Legacy => self.archive.append_private(locator).await,
            PrivateFormat::Selective => self.archive.append_selective(locator).await,
        };
        let seq = match appended {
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
        match format {
            PrivateFormat::Legacy => {
                let (scope, evidence) = store.read_evidence(seq, locator).await?;
                self.apply_protected(seq, ApplyBatch::Private(&scope, &evidence, locator))
                    .await?;
            }
            PrivateFormat::Selective => {
                let (scope, evidence) = store.read_selective(seq, locator).await?;
                self.apply_protected(seq, ApplyBatch::Selective(&scope, &evidence, locator))
                    .await?;
            }
        }
        self.poisoned = false;
        Ok(seq)
    }

    async fn apply_protected(&self, seq: Seq, batch: ApplyBatch<'_>) -> Result<(), ProjectionError> {
        let mut conn = self.pool.acquire().await.map_err(|_| ProjectionError::PrivateDb)?;
        projection::apply_batch(&mut conn, projection::LIVE, seq, batch).await
    }
}
