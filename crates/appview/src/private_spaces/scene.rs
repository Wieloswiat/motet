//! An internal scene page; no HTTP method exposes it.

use std::fmt;
use std::io;
use std::time::Duration;

use atproto_dasl::{DecodeConfig, from_slice_to_json_with_config};
use atproto_space::RecordUri;
use motet_rules::world::Place;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;

use super::{Client, MEMBERS_SCENE, MemberCredential, ReaderError, ReaderRequest, known_space};
use crate::archive::private::PrivateStore;
use crate::auth::store::SessionRef;
use crate::private_spaces::access::PrivateResponse;
use crate::projection::private_scene::{self, BodyRef};

const STAGE_TIMEOUT: Duration = Duration::from_secs(10);
const PAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum SceneError {
    #[error(transparent)]
    Reader(#[from] ReaderError),
    #[error("private scene is unavailable")]
    Unavailable,
    #[error("private scene decision history exceeded the read budget")]
    DecisionBudget,
    #[error("private scene payload exceeded the read budget")]
    ByteBudget,
    #[error("private scene changed while staging the page")]
    Changed,
}

impl From<private_scene::Error> for SceneError {
    fn from(error: private_scene::Error) -> Self {
        match error {
            private_scene::Error::Budget => Self::DecisionBudget,
            private_scene::Error::Unavailable => Self::Unavailable,
        }
    }
}

/// The staged buffer is readable only through a consuming, fresh reader check.
pub struct StagedScene<'client, 'pds> {
    reader: ReaderRequest<'client, 'pds>,
    pool: PgPool,
    watermark: i64,
}

impl fmt::Debug for StagedScene<'_, '_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("StagedScene").finish_non_exhaustive()
    }
}

impl StagedScene<'_, '_> {
    /// A concurrent projection commit may include a closing or verified absence.
    /// The global watermark also rejects unrelated commits. A wired route
    /// should check only the relevant heads instead. A commit after this check
    /// can still race output, like a later revocation.
    pub async fn release(self, sponsor: &MemberCredential) -> Result<Vec<u8>, SceneError> {
        let current = tokio::time::timeout(STAGE_TIMEOUT, async {
            let mut conn = self.pool.acquire().await.map_err(|_| SceneError::Unavailable)?;
            private_scene::watermark(&mut conn).await.map_err(SceneError::from)
        })
        .await
        .map_err(|_| SceneError::Unavailable)??;
        if current != Some(self.watermark) {
            return Err(SceneError::Changed);
        }
        self.reader.release(sponsor).await.map_err(SceneError::Reader)
    }
}

impl<'pds> Client<'pds> {
    /// Read one members-scene page for the live session, then stage it for a
    /// fresh check before output. This does not expose a route or cache entry.
    pub async fn stage_admitted_scene(
        &self,
        session: &SessionRef,
        pool: &PgPool,
        store: &PrivateStore,
        world: &str,
        scene: &str,
        after: Option<Place>,
    ) -> Result<StagedScene<'_, 'pds>, SceneError> {
        tokio::time::timeout(STAGE_TIMEOUT, async {
            let space = known_space(world, &format!("at:space/{world}/{MEMBERS_SCENE}/{scene}"))
                .map_err(|_| ReaderError::NotFound)?;
            let reader = self.begin_reader(session, space).await?;
            let audience = reader.audience();
            let plan = private_scene::plan(pool, audience, after)
                .await?
                .ok_or(ReaderError::NotFound)?;
            let mut remaining = PAGE_BYTES;
            let scene = materialize(store, plan.scene, &mut remaining).await?;
            let mut places = Vec::with_capacity(plan.places.len());
            for (place, body) in plan.places {
                let post = match body {
                    Some(body) => Some(materialize(store, body, &mut remaining).await?),
                    None => None,
                };
                places.push(PlacedPost { place, post });
            }
            let mut output = BoundedPage(Vec::new());
            serde_json::to_writer(
                &mut output,
                &Page {
                    scene,
                    places,
                    next: plan.next,
                },
            )
            .map_err(|error| {
                if error.is_io() {
                    SceneError::ByteBudget
                } else {
                    SceneError::Unavailable
                }
            })?;
            let response = PrivateResponse::new(audience.clone(), output.0);
            let reader = reader.stage(response)?;
            Ok(StagedScene {
                reader,
                pool: pool.clone(),
                watermark: plan.watermark,
            })
        })
        .await
        .map_err(|_| SceneError::Unavailable)?
    }
}

#[derive(Serialize)]
struct Page {
    scene: PinnedRecord,
    places: Vec<PlacedPost>,
    next: Option<Place>,
}

#[derive(Serialize)]
struct PlacedPost {
    place: Place,
    post: Option<PinnedRecord>,
}

#[derive(Serialize)]
struct PinnedRecord {
    uri: String,
    cid: String,
    value: Value,
}

async fn materialize(store: &PrivateStore, body: BodyRef, remaining: &mut usize) -> Result<PinnedRecord, SceneError> {
    let raw = store
        .read_payload(&body.scope, &body.pin, body.locator)
        .await
        .map_err(|_| SceneError::Unavailable)?;
    *remaining = remaining.checked_sub(raw.len()).ok_or(SceneError::ByteBudget)?;
    let config = DecodeConfig::default().with_no_floats(true).with_int64_range_only(true);
    let value = from_slice_to_json_with_config(&raw, config).map_err(|_| SceneError::Unavailable)?;
    let space = body
        .scope
        .space
        .space_ref()
        .parse()
        .map_err(|_| SceneError::Unavailable)?;
    let uri = RecordUri::new(
        space,
        body.scope.repo,
        body.pin.address.collection,
        body.pin.address.rkey,
    );
    Ok(PinnedRecord {
        uri: uri.to_string(),
        cid: body.pin.cid,
        value,
    })
}

struct BoundedPage(Vec<u8>);

impl io::Write for BoundedPage {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > PAGE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("private scene page exceeded limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
