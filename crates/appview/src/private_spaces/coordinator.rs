//! Refresh and read one bounded members-scene page in a controlled runtime.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use atproto_space::Commit;
use motet_rules::world::Place;
use sqlx::PgPool;
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

use super::reader::CheckedReader;
use super::scene::{PageFormat, stage_parsed_page};
use super::{Client, ReaderError, SceneError, SceneSelection};
use crate::archive::private::{PrivateArchiveError, PrivateStore, SnapshotHead};
use crate::auth::store::SessionRef;
use crate::indexer::{AuthorRetentionBudget, IndexError, Indexer, PrivateIngestScope};
use crate::private_spaces::access::SpaceGeneration;
use crate::private_spaces::snapshot::{RepoHost, VerifiedSceneRepo};
use crate::projection::private_scene::{self, AuthorCheckpoint, RefreshError, RefreshPlan, RefreshState, RefreshView};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
const WRITER_WAIT: Duration = Duration::from_secs(2);
const MAX_AUTHORS: usize = 4;

/// The internal coordinator never turns incomplete work into an empty page.
#[derive(Debug, thiserror::Error)]
pub enum SceneReadError {
    #[error(transparent)]
    Reader(#[from] ReaderError),
    #[error(transparent)]
    Page(#[from] SceneError),
    #[error("a private author snapshot or commit could not be verified")]
    AuthorSource,
    #[error("the verified private scene page is no longer current")]
    Stale,
    #[error("the private scene refresh exhausted its budget")]
    Budget,
    #[error("the private scene is temporarily unavailable")]
    Unavailable,
}

impl From<RefreshError> for SceneReadError {
    fn from(error: RefreshError) -> Self {
        match error {
            RefreshError::Stale => Self::Stale,
            RefreshError::Budget => Self::Budget,
            RefreshError::Unavailable => Self::Unavailable,
        }
    }
}

/// Construct once with the existing Indexer and the same protected archive.
pub struct SceneRuntime {
    pool: PgPool,
    store: Arc<PrivateStore>,
    indexer: Arc<Mutex<Indexer>>,
    slots: Arc<Semaphore>,
}

impl fmt::Debug for SceneRuntime {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SceneRuntime").finish_non_exhaustive()
    }
}

struct WriteTurn {
    _slot: OwnedSemaphorePermit,
    budget: AuthorRetentionBudget,
}

#[derive(Default)]
struct AuthorWork {
    needs_star: bool,
    retained_head: Option<AuthorCheckpoint>,
}

struct ObservedAuthor {
    source: RepoHost,
    checkpoint: AuthorCheckpoint,
}

impl SceneRuntime {
    #[must_use]
    pub fn new(pool: PgPool, restricted_store: Arc<PrivateStore>, indexer: Arc<Mutex<Indexer>>) -> Self {
        Self {
            pool,
            store: restricted_store,
            indexer,
            slots: Arc::new(Semaphore::new(1)),
        }
    }

    /// Run one explicit same-session request. A cursor selects a page, not an
    /// author, a reader verdict, or a Space incarnation.
    pub async fn read(
        &self,
        client: &Client<'_>,
        session: &SessionRef,
        selection: SceneSelection,
        after: Option<Place>,
    ) -> Result<Vec<u8>, SceneReadError> {
        self.read_format(client, session, selection, after, PageFormat::Pinned)
            .await
    }

    pub(in crate::private_spaces) async fn read_play(
        &self,
        client: &Client<'_>,
        session: &SessionRef,
        selection: SceneSelection,
        after: Option<Place>,
    ) -> Result<Vec<u8>, SceneReadError> {
        self.read_format(client, session, selection, after, PageFormat::Play(BTreeMap::new()))
            .await
    }

    async fn read_format(
        &self,
        client: &Client<'_>,
        session: &SessionRef,
        selection: SceneSelection,
        after: Option<Place>,
        format: PageFormat,
    ) -> Result<Vec<u8>, SceneReadError> {
        let turn = WriteTurn {
            _slot: Arc::clone(&self.slots)
                .try_acquire_owned()
                .map_err(|_| SceneReadError::Unavailable)?,
            budget: AuthorRetentionBudget::default(),
        };
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            Box::pin(self.read_page(client, session, selection, after, turn, format)),
        )
        .await
        .map_err(|_| SceneReadError::Budget)?
    }

    async fn read_page(
        &self,
        client: &Client<'_>,
        session: &SessionRef,
        selection: SceneSelection,
        after: Option<Place>,
        turn: WriteTurn,
        mut format: PageFormat,
    ) -> Result<Vec<u8>, SceneReadError> {
        let reader = client.begin_selected_reader(session, &selection).await?;
        let world = reader.world_snapshot().await?;
        let commit = world.commit().clone();
        let head = SnapshotHead::verified(&world).map_err(|_| SceneReadError::Unavailable)?;
        reader.recheck_world_snapshot(&commit).await?;
        let audience = reader.audience();
        let (seq, turn, world) = self.append_world(world, audience.clone(), turn).await?;
        let (plan, initial) = private_scene::plan_refresh(&self.pool, audience, seq, &head, after).await?;
        if let PageFormat::Play(rolls) = &mut format {
            *rolls = plan.rolls(&world)?;
        }
        drop(world);
        let plan = Arc::new(plan);
        let (_turn, authors) = self.refresh_authors(&reader, &commit, &plan, &initial, turn).await?;
        self.release_page(reader, &commit, &plan, &authors, format).await
    }

    async fn refresh_authors(
        &self,
        reader: &CheckedReader<'_, '_>,
        world: &Commit,
        plan: &Arc<RefreshPlan>,
        initial: &RefreshView,
        mut turn: WriteTurn,
    ) -> Result<(WriteTurn, Vec<ObservedAuthor>), SceneReadError> {
        let work = author_work(initial)?;
        let mut observations = Vec::with_capacity(work.len());
        for (author, job) in work {
            let (source, checkpoint) = if job.needs_star {
                // Keep one full verified author set in memory at a time.
                let (snapshot, source) = reader.author_snapshot(author).await.map_err(author_error)?;
                let head = SnapshotHead::verified(&snapshot).map_err(|_| SceneReadError::AuthorSource)?;
                reader.check_author_head(&source, &head).await.map_err(author_error)?;
                reader.recheck_world_snapshot(world).await?;
                let (seq, returned) = self
                    .append_author(snapshot, reader.audience().clone(), Arc::clone(plan), turn)
                    .await?;
                turn = returned;
                (source, AuthorCheckpoint { seq, head })
            } else {
                let checkpoint = job.retained_head.ok_or(SceneReadError::Unavailable)?;
                let source = reader
                    .observe_author_head(author, &checkpoint.head)
                    .await
                    .map_err(author_error)?;
                (source, checkpoint)
            };
            observations.push(ObservedAuthor { source, checkpoint });
        }
        Ok((turn, observations))
    }

    async fn release_page(
        &self,
        reader: CheckedReader<'_, '_>,
        world: &Commit,
        plan: &RefreshPlan,
        authors: &[ObservedAuthor],
        format: PageFormat,
    ) -> Result<Vec<u8>, SceneReadError> {
        let ready = private_scene::resolve_refresh(&self.pool, plan).await?;
        check_retained_heads(&ready, authors)?;
        let bodies = ready
            .places
            .iter()
            .map(|slot| {
                let body = match &slot.state {
                    RefreshState::Retained { body, .. } => Some(body.clone()),
                    RefreshState::Tombstone => None,
                    RefreshState::NeedsSnapshot(_) | RefreshState::NeedsRetention(_) => {
                        return Err(SceneReadError::Unavailable);
                    }
                };
                Ok((slot.place, body))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let staged = stage_parsed_page(reader, &self.store, ready.scene.clone(), bodies, ready.next, format).await?;
        for observed in authors {
            staged
                .check_author_head(&observed.source, &observed.checkpoint.head)
                .await
                .map_err(author_error)?;
        }
        let touched: Vec<_> = authors
            .iter()
            .map(|observed| (observed.source.repo.as_str(), &observed.checkpoint))
            .collect();
        if private_scene::resolve_refresh_checked(&self.pool, plan, &touched).await? != ready {
            return Err(SceneReadError::Stale);
        }
        // Observe the live reader last. Independent authorities and the local
        // database cannot share an atomic snapshot with output.
        Ok(staged.release_world_snapshot(world).await?)
    }

    async fn writer(&self) -> Result<OwnedMutexGuard<Indexer>, SceneReadError> {
        tokio::time::timeout(WRITER_WAIT, Arc::clone(&self.indexer).lock_owned())
            .await
            .map_err(|_| SceneReadError::Unavailable)
    }

    async fn append_world(
        &self,
        snapshot: VerifiedSceneRepo,
        mut audience: SpaceGeneration,
        turn: WriteTurn,
    ) -> Result<(u64, WriteTurn, VerifiedSceneRepo), SceneReadError> {
        let mut writer = self.writer().await?;
        let world = audience.space.authority.clone();
        // The local guard fences competing appends, not changes at any remote.
        // Once started, finish append and apply even if the request disconnects.
        tokio::spawn(async move {
            let seq = writer
                .ingest_private(PrivateIngestScope::new(&mut audience, &world), &snapshot)
                .await
                .map_err(|error| index_error(&error))?;
            Ok((seq, turn, snapshot))
        })
        .await
        .map_err(|_| SceneReadError::Unavailable)?
    }

    async fn append_author(
        &self,
        snapshot: VerifiedSceneRepo,
        mut audience: SpaceGeneration,
        plan: Arc<RefreshPlan>,
        mut turn: WriteTurn,
    ) -> Result<(u64, WriteTurn), SceneReadError> {
        let mut writer = self.writer().await?;
        let pool = self.pool.clone();
        let author = snapshot.commit().repo.clone();
        tokio::spawn(async move {
            private_scene::check_refresh_world(&pool, &plan).await?;
            let seq = writer
                .ingest_private(PrivateIngestScope::new(&mut audience, &author), &snapshot)
                .await
                .map_err(|error| index_error(&error))?;
            let observed = private_scene::resolve_refresh(&pool, &plan).await?;
            for slot in observed.places {
                match slot.state {
                    RefreshState::NeedsRetention(post) if post.author == author => {
                        writer
                            .retain_private_author(
                                PrivateIngestScope::new(&mut audience, &author),
                                &snapshot,
                                &post.rkey,
                                &post.cid,
                                &mut turn.budget,
                            )
                            .await
                            .map_err(|error| index_error(&error))?;
                    }
                    RefreshState::NeedsSnapshot(post) if post.author == author => {
                        return Err(SceneReadError::Unavailable);
                    }
                    _ => {}
                }
            }
            Ok((seq, turn))
        })
        .await
        .map_err(|_| SceneReadError::Unavailable)?
    }
}

fn author_work(view: &RefreshView) -> Result<BTreeMap<&str, AuthorWork>, SceneReadError> {
    let mut group = BTreeMap::<_, AuthorWork>::new();
    for slot in &view.places {
        match &slot.state {
            RefreshState::NeedsSnapshot(post) | RefreshState::NeedsRetention(post) => {
                group.entry(post.author.as_str()).or_default().needs_star = true;
            }
            RefreshState::Retained { body, author, .. } => {
                let job = group.entry(body.scope.repo.as_str()).or_default();
                if job.retained_head.as_ref().is_some_and(|head| head != author) {
                    return Err(SceneReadError::Unavailable);
                }
                job.retained_head = Some(author.clone());
            }
            RefreshState::Tombstone => {}
        }
    }
    if group.len() > MAX_AUTHORS {
        return Err(SceneReadError::Budget);
    }
    Ok(group)
}

fn check_retained_heads(view: &RefreshView, authors: &[ObservedAuthor]) -> Result<(), SceneReadError> {
    for slot in &view.places {
        if let RefreshState::Retained { body, author, .. } = &slot.state
            && !authors
                .iter()
                .any(|observed| observed.source.repo == body.scope.repo && observed.checkpoint == *author)
        {
            return Err(SceneReadError::Stale);
        }
    }
    Ok(())
}

fn author_error(error: ReaderError) -> SceneReadError {
    match error {
        ReaderError::Unavailable => SceneReadError::AuthorSource,
        ReaderError::Stale => SceneReadError::Stale,
        other => other.into(),
    }
}

fn index_error(error: &IndexError) -> SceneReadError {
    match error {
        IndexError::PrivateArchive(PrivateArchiveError::Revision) => SceneReadError::Stale,
        IndexError::PrivateArchive(PrivateArchiveError::Limit) => SceneReadError::Budget,
        _ => SceneReadError::Unavailable,
    }
}
