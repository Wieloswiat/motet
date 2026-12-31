//! Read plans for exactly one authorized members-scene generation.

use std::collections::{BTreeMap, BTreeSet};

use atproto_space::{RecordUri, SpaceUri};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_dicedefs::Result as Roll;
use motet_lexicons::{
    at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing, at_motet_pilot_post::Post,
    at_motet_pilot_scene::Scene,
};
use motet_rules::world::Place;
use sqlx::{PgConnection, PgExecutor, PgPool, Postgres, Transaction, types::Json};

use crate::archive::private::evidence::WorldDecision;
use crate::archive::private::selective::Admission as AdmissionPin;
use crate::archive::private::{Locator, RecordAddress, RecordPin, RepoScope, SnapshotHead};
use crate::private_spaces::access::SpaceGeneration;
use crate::private_spaces::snapshot::VerifiedSceneRepo;

// A ceiling on World decision history examined, not just on replies returned.
const DECISION_LIMIT: i64 = 512;
const PAGE_SIZE: usize = 16;
pub(crate) const MAX_AUTHORS: usize = 4;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("private scene is unavailable")]
    Unavailable,
    #[error("private scene decision history exceeded the read budget")]
    Budget,
}

fn db(_: sqlx::Error) -> Error {
    Error::Unavailable
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BodyRef {
    pub(crate) scope: RepoScope,
    pub(crate) pin: RecordPin,
    pub(crate) locator: Locator,
}

impl BodyRef {
    fn new(
        audience: &SpaceGeneration,
        repo: &str,
        collection: &str,
        rkey: String,
        cid: String,
        locator: &[u8],
    ) -> Result<Self, Error> {
        Ok(Self {
            scope: RepoScope::for_job(audience, repo),
            pin: RecordPin {
                address: RecordAddress {
                    collection: collection.into(),
                    rkey,
                },
                cid,
            },
            locator: Locator::from_bytes(locator).map_err(|_| Error::Unavailable)?,
        })
    }
}

pub(crate) struct Plan {
    pub(crate) scene: BodyRef,
    pub(crate) places: Vec<(Place, Option<BodyRef>)>,
    pub(crate) next: Option<Place>,
    pub(crate) watermark: i64,
}

pub(crate) async fn watermark(conn: &mut PgConnection) -> Result<Option<i64>, Error> {
    sqlx::query_scalar("SELECT archive_seq FROM projection.meta")
        .fetch_one(conn)
        .await
        .map_err(db)
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RefreshError {
    #[error("the prepared private scene changed")]
    Stale,
    #[error("private scene decision history exceeded the read budget")]
    Budget,
    #[error("the prepared private scene is unavailable")]
    Unavailable,
}

impl From<Error> for RefreshError {
    fn from(error: Error) -> Self {
        match error {
            Error::Unavailable => Self::Unavailable,
            Error::Budget => Self::Budget,
        }
    }
}

pub(crate) struct RefreshPlan {
    audience: SpaceGeneration,
    world_seq: u64,
    world_head: SnapshotHead,
    scene: BodyRef,
    // Includes at most one continuation candidate, which is not hydrated.
    candidates: Vec<Candidate>,
    visible: usize,
}

// Read these fields from the authenticated World snapshot. Do not retain
// private grant or request IDs in the projection or replay evidence.
#[derive(Default)]
pub(crate) struct Proof {
    pub(crate) roll: Option<Roll>,
    pub(crate) npc_grant: Option<String>,
    pub(crate) roll_prompt: Option<String>,
}

impl RefreshPlan {
    pub(crate) fn proofs(&self, world: &VerifiedSceneRepo) -> Result<BTreeMap<Place, Proof>, RefreshError> {
        RepoScope::for_job(&self.audience, &self.audience.space.authority)
            .check(world)
            .map_err(|_| RefreshError::Unavailable)?;
        if SnapshotHead::verified(world).as_ref().ok() != Some(&self.world_head) {
            return Err(RefreshError::Stale);
        }
        Ok(self
            .candidates
            .iter()
            .take(self.visible)
            .filter(|candidate| !candidate.closed)
            .filter_map(|candidate| candidate.proof(world).map(|proof| (candidate.admission.place, proof)))
            .collect())
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct RefreshView {
    pub(crate) scene: BodyRef,
    pub(crate) places: Vec<RefreshPlace>,
    pub(crate) next: Option<Place>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct RefreshPlace {
    pub(crate) place: Place,
    pub(crate) state: RefreshState,
}

#[derive(PartialEq, Eq)]
pub(crate) enum RefreshState {
    Tombstone,
    NeedsSnapshot(ExactPost),
    NeedsRetention(ExactPost),
    Retained {
        body: BodyRef,
        author: AuthorCheckpoint,
        retained_seq: u64,
    },
}

#[derive(PartialEq, Eq)]
pub(crate) struct ExactPost {
    pub(crate) author: String,
    pub(crate) rkey: String,
    pub(crate) cid: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AuthorCheckpoint {
    pub(crate) seq: u64,
    pub(crate) head: SnapshotHead,
}

/// Pin one prefix of the current World decisions. The writer may enrich its
/// author state, but it may not swap the prepared World or skip earlier places.
pub(crate) async fn plan_refresh(
    pool: &PgPool,
    audience: &SpaceGeneration,
    world_seq: u64,
    world_head: &SnapshotHead,
    after: Option<Place>,
) -> Result<(RefreshPlan, RefreshView), RefreshError> {
    let mut tx = read_snapshot(pool).await?;
    let scene = projected_world(&mut *tx, audience, world_seq, world_head).await?;
    let space_ref = audience.space.space_ref();
    let space = space_ref.parse().map_err(|_| RefreshError::Unavailable)?;
    let generation = audience.generation.to_string();
    let candidates = decisions(&mut tx, &space, &space_ref, &generation, after).await?;
    let observations = observe_posts(&mut tx, &space_ref, &generation, &candidates).await?;
    let mut selected = Vec::new();
    let mut places = Vec::new();
    let mut authors = BTreeSet::new();
    let mut visible = 0;
    for (candidate, observation) in candidates.into_iter().zip(observations) {
        let Some(place) = observation.place(audience, &candidate)? else {
            continue;
        };
        // Keep the first excluded place for lookahead, not hydration. Never
        // skip a fifth author to fit later posts from an earlier author.
        if !matches!(place.state, RefreshState::Tombstone) && !authors.contains(&candidate.post.author_did) {
            authors.insert(candidate.post.author_did.clone());
        }
        selected.push(candidate);
        places.push(place);
        if places.len() > PAGE_SIZE || authors.len() > MAX_AUTHORS {
            break;
        }
        visible += 1;
    }
    tx.commit().await.map_err(db)?;
    let view = refresh_view(scene.clone(), places, visible);
    Ok((
        RefreshPlan {
            audience: audience.clone(),
            world_seq,
            world_head: world_head.clone(),
            scene,
            candidates: selected,
            visible,
        },
        view,
    ))
}

/// Check the pinned World under the single writer before an author append.
/// Neither World decision history nor author state is queried here.
pub(crate) async fn check_refresh_world(pool: &PgPool, plan: &RefreshPlan) -> Result<(), RefreshError> {
    let scene = projected_world(pool, &plan.audience, plan.world_seq, &plan.world_head).await?;
    same_scene(plan, &scene)
}

/// Re-observe exactly the selected prefix in one consistent projection view.
/// Retaining a body does not advance its author head; compare the resulting
/// retention positions and locators, not just the head, before release.
pub(crate) async fn resolve_refresh(pool: &PgPool, plan: &RefreshPlan) -> Result<RefreshView, RefreshError> {
    resolve_refresh_checked(pool, plan, &[]).await
}

/// Recheck touched authors, including text-free places, in the same SQL
/// snapshot as the World and the page. The lookahead does not grant an author check.
pub(crate) async fn resolve_refresh_checked(
    pool: &PgPool,
    plan: &RefreshPlan,
    touched: &[(&str, &AuthorCheckpoint)],
) -> Result<RefreshView, RefreshError> {
    if touched.len() > MAX_AUTHORS {
        return Err(RefreshError::Budget);
    }
    let mut tx = read_snapshot(pool).await?;
    let scene = projected_world(&mut *tx, &plan.audience, plan.world_seq, &plan.world_head).await?;
    same_scene(plan, &scene)?;
    let observations = observe_posts(
        &mut tx,
        &plan.audience.space.space_ref(),
        &plan.audience.generation.to_string(),
        &plan.candidates,
    )
    .await?;
    let selected = plan.candidates.iter().zip(&observations).take(plan.visible);
    for &(author, expected) in touched {
        let (_, observed) = selected
            .clone()
            .find(|(candidate, _)| candidate.post.author_did == author)
            .ok_or(RefreshError::Unavailable)?;
        let (seq, rev, digest) = observed.author_head()?;
        if seq != expected.seq || rev != expected.head.rev.as_str() || digest != &expected.head.digest {
            return Err(RefreshError::Stale);
        }
    }
    let places = plan
        .candidates
        .iter()
        .zip(observations)
        .map(|(candidate, observation)| observation.place(&plan.audience, candidate)?.ok_or(RefreshError::Stale))
        .collect::<Result<Vec<_>, _>>()?;
    tx.commit().await.map_err(db)?;
    Ok(refresh_view(scene, places, plan.visible))
}

fn refresh_view(scene: BodyRef, mut places: Vec<RefreshPlace>, visible: usize) -> RefreshView {
    let next = if places.len() > visible {
        places.truncate(visible);
        places.last().map(|place| place.place)
    } else {
        None
    };
    RefreshView { scene, places, next }
}

fn same_scene(plan: &RefreshPlan, scene: &BodyRef) -> Result<(), RefreshError> {
    if &plan.scene == scene {
        Ok(())
    } else {
        Err(RefreshError::Stale)
    }
}

async fn projected_world<'a>(
    conn: impl PgExecutor<'a>,
    audience: &SpaceGeneration,
    world_seq: u64,
    world_head: &SnapshotHead,
) -> Result<BodyRef, RefreshError> {
    let position = i64::try_from(world_seq).map_err(|_| RefreshError::Unavailable)?;
    let row: Option<(bool, Option<String>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT (h.archive_seq,h.rev,h.digest)=($6,$7,$8), c.cid, v.payload
         FROM projection.private_heads h
         LEFT JOIN projection.private_current c ON (c.space,c.generation,c.repo)=(h.space,h.generation,h.repo)
           AND (c.collection,c.rkey)=($4,$5)
           AND NOT EXISTS (
               SELECT 1 FROM projection.private_removals r
               WHERE (r.space,r.generation,r.repo,r.collection,r.rkey)=(c.space,c.generation,c.repo,c.collection,c.rkey)
           )
         LEFT JOIN projection.private_versions v ON (v.space,v.generation,v.repo,v.collection,v.rkey,v.cid)=
               (c.space,c.generation,c.repo,c.collection,c.rkey,c.cid)
         WHERE (h.space,h.generation,h.repo)=($1,$2,$3)",
    )
    .bind(audience.space.space_ref())
    .bind(audience.generation.to_string())
    .bind(&audience.space.authority)
    .bind(Scene::NSID)
    .bind(&audience.space.key)
    .bind(position)
    .bind(&world_head.rev)
    .bind(world_head.digest.as_slice())
    .fetch_optional(conn)
    .await
    .map_err(db)?;
    let (matches, cid, locator) = row.ok_or(RefreshError::Unavailable)?;
    if !matches {
        return Err(RefreshError::Stale);
    }
    Ok(BodyRef::new(
        audience,
        &audience.space.authority,
        Scene::NSID,
        audience.space.key.clone(),
        cid.ok_or(RefreshError::Unavailable)?,
        &locator.ok_or(RefreshError::Unavailable)?,
    )?)
}

async fn read_snapshot(pool: &PgPool) -> Result<Transaction<'_, Postgres>, Error> {
    let mut tx = pool.begin().await.map_err(db)?;
    sqlx::raw_sql(
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
                   SET LOCAL statement_timeout = '2s'; SET LOCAL search_path TO projection",
    )
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    Ok(tx)
}

struct Candidate {
    admission: AdmissionPin,
    post: RecordUri,
    cid: String,
    closed: bool,
}

pub(crate) async fn plan(
    pool: &PgPool,
    audience: &SpaceGeneration,
    after: Option<Place>,
) -> Result<Option<Plan>, Error> {
    let space_ref = audience.space.space_ref();
    let space: SpaceUri = space_ref.parse().map_err(|_| Error::Unavailable)?;
    let world = space.space_did.as_str();
    let generation = audience.generation.to_string();
    let mut tx = read_snapshot(pool).await?;
    let scene: Option<(String, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT c.cid, v.payload FROM projection.private_current c
         LEFT JOIN projection.private_versions v USING (space,generation,repo,collection,rkey,cid)
         WHERE c.space=$1 AND c.generation=$2 AND c.repo=$3 AND c.collection=$4 AND c.rkey=$5
           AND NOT EXISTS (
              SELECT 1 FROM projection.private_removals r
              WHERE r.space=$1 AND r.generation=$2 AND r.repo=$3 AND r.collection=$4 AND r.rkey=$5
           )",
    )
    .bind(&space_ref)
    .bind(&generation)
    .bind(world)
    .bind(Scene::NSID)
    .bind(space.space_key.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let Some((cid, locator)) = scene else { return Ok(None) };
    let scene = BodyRef::new(
        audience,
        world,
        Scene::NSID,
        space.space_key.as_str().into(),
        cid,
        &locator.ok_or(Error::Unavailable)?,
    )?;
    let decisions = decisions(&mut tx, &space, &space_ref, &generation, after).await?;
    let mut places = post_bodies(&mut tx, audience, &space_ref, &generation, decisions).await?;
    let next = if places.len() > PAGE_SIZE {
        places.truncate(PAGE_SIZE);
        places.last().map(|(place, _)| *place)
    } else {
        None
    };
    let watermark = watermark(&mut tx).await?.ok_or(Error::Unavailable)?;
    tx.commit().await.map_err(db)?;
    Ok(Some(Plan {
        scene,
        places,
        next,
        watermark,
    }))
}

type DecisionRow = (String, String, String, bool, Json<WorldDecision>);

async fn decisions(
    conn: &mut PgConnection,
    space: &SpaceUri,
    space_ref: &str,
    generation: &str,
    after: Option<Place>,
) -> Result<Vec<Candidate>, Error> {
    let rows: Vec<DecisionRow> = sqlx::query_as(
        "WITH bounded AS MATERIALIZED (
            SELECT collection,rkey,cid,decision FROM private_versions
            WHERE space=$1 AND generation=$2 AND repo=$3 AND collection IN ($4,$5) LIMIT $6
         ) SELECT v.collection,v.rkey,v.cid,CASE WHEN v.collection=$4 THEN EXISTS (
            SELECT 1 FROM private_current c WHERE c.space=$1 AND c.generation=$2
              AND c.repo=$3 AND (c.collection,c.rkey,c.cid)=(v.collection,v.rkey,v.cid)
              AND NOT EXISTS (
                 SELECT 1 FROM private_removals r WHERE r.space=$1 AND r.generation=$2
                   AND r.repo=$3 AND (r.collection,r.rkey)=(v.collection,v.rkey)
              ) AND NOT EXISTS (
                 SELECT 1 FROM private_versions h WHERE h.space=$1 AND h.generation=$2
                   AND h.repo=$3 AND (h.collection,h.rkey)=(v.collection,v.rkey) AND h.cid<>v.cid
              )
         ) ELSE false END,v.decision FROM bounded v",
    )
    .bind(space_ref)
    .bind(generation)
    .bind(&space.space_did)
    .bind(Admission::NSID)
    .bind(Closing::NSID)
    .bind(DECISION_LIMIT + 1)
    .fetch_all(conn)
    .await
    .map_err(db)?;
    if i64::try_from(rows.len()).map_err(|_| Error::Budget)? > DECISION_LIMIT {
        return Err(Error::Budget);
    }
    let mut admissions = BTreeMap::new();
    let mut closings = BTreeSet::new();
    for (collection, rkey, cid, current, Json(decision)) in rows {
        match (collection.as_str(), decision) {
            (Admission::NSID, WorldDecision::Admission(admission)) if admission.scene == space.space_key.as_str() => {
                let place = place(admission.place.epoch, admission.place.seq)?;
                let uri = RecordUri::new(space.clone(), space.space_did.clone(), collection, rkey);
                admissions
                    .entry(place)
                    .and_modify(|candidate| *candidate = None)
                    .or_insert(Some((current, uri, cid, admission)));
            }
            (Closing::NSID, WorldDecision::Closing(closing)) if closing.scene == space.space_key.as_str() => {
                let place = place(closing.place.epoch, closing.place.seq)?;
                closings.insert((
                    place,
                    closing.admission.uri,
                    closing.admission.cid,
                    closing.post.uri,
                    closing.post.cid,
                ));
            }
            _ => return Err(Error::Unavailable),
        }
    }
    // A current CID cannot revive an earlier decision after a verified removal
    // or an ambiguous mutation. Historical closings still suppress exact pins.
    // Repo/archive positions cannot order independent repos.
    let mut out = Vec::new();
    for (place, entry) in admissions {
        let Some((true, uri, cid, admission)) = entry else {
            continue;
        };
        if admission.replaces.is_some() {
            continue;
        }
        let post = RecordUri::parse(&admission.post.uri).map_err(|_| Error::Unavailable)?;
        if post.space != *space
            || post.author_did != admission.author
            || post.collection != Post::NSID
            || post.to_string() != admission.post.uri
        {
            return Err(Error::Unavailable);
        }
        let identity = (place, uri.to_string(), cid, admission.post.uri, admission.post.cid);
        let closed = closings.contains(&identity);
        out.push(Candidate {
            admission: AdmissionPin {
                uri: identity.1,
                cid: identity.2,
                place,
            },
            post,
            cid: identity.4,
            closed,
        });
    }
    Ok(unique_placements(out, after))
}

// A second definite placement invalidates the exact pin even when the first is
// before the cursor. An independently authenticated closing can still show a tombstone.
fn unique_placements(candidates: Vec<Candidate>, after: Option<Place>) -> Vec<Candidate> {
    let mut duplicates = vec![false; candidates.len()];
    let mut first = BTreeMap::new();
    for (index, candidate) in candidates.iter().enumerate() {
        let exact_pin = (
            candidate.post.author_did.as_str(),
            candidate.post.rkey.as_str(),
            candidate.cid.as_str(),
        );
        let previous = first.entry(exact_pin).or_insert(index);
        if *previous != index {
            if let Some(flag) = duplicates.get_mut(*previous) {
                *flag = true;
            }
            if let Some(flag) = duplicates.get_mut(index) {
                *flag = true;
            }
        }
    }
    candidates
        .into_iter()
        .zip(duplicates)
        .filter_map(|(candidate, duplicate)| {
            let visible =
                (candidate.closed || !duplicate) && after.is_none_or(|cursor| candidate.admission.place > cursor);
            visible.then_some(candidate)
        })
        .collect()
}

/// Used by live planning and replay in the caller's projection transaction.
pub(super) async fn retention_admission(
    conn: &mut PgConnection,
    space_ref: &str,
    generation: &str,
    author: &str,
    pin: &RecordPin,
) -> Result<Option<AdmissionPin>, Error> {
    let space = space_ref.parse().map_err(|_| Error::Unavailable)?;
    let rkey = pin.address.rkey.as_str();
    let cid = pin.cid.as_str();
    Ok(decisions(conn, &space, space_ref, generation, None)
        .await?
        .into_iter()
        .find(|candidate| {
            !candidate.closed
                && candidate.post.author_did == author
                && candidate.post.rkey == rkey
                && candidate.cid == cid
        })
        .map(|candidate| candidate.admission))
}

fn place(epoch: u64, seq: u64) -> Result<Place, Error> {
    Ok(Place {
        epoch: epoch.try_into().map_err(|_| Error::Unavailable)?,
        seq,
    })
}

#[derive(sqlx::FromRow)]
struct PostObservation {
    removed: bool,
    is_current: bool,
    ambiguous: bool,
    retention: Option<String>,
    locator: Option<Vec<u8>>,
    retained_seq: Option<i64>,
    author_seq: Option<i64>,
    author_rev: Option<String>,
    author_digest: Option<Vec<u8>>,
}

impl PostObservation {
    fn place(&self, audience: &SpaceGeneration, candidate: &Candidate) -> Result<Option<RefreshPlace>, RefreshError> {
        let place = candidate.admission.place;
        if candidate.closed || self.removed {
            return Ok(Some(RefreshPlace {
                place,
                state: RefreshState::Tombstone,
            }));
        }
        if self.ambiguous {
            return Ok(None);
        }
        let state = if self.is_current {
            self.current_state(audience, candidate)?
        } else {
            // An author snapshot may predate the admission; no exact pin is
            // not a verified removal and cannot justify skipping this place.
            RefreshState::NeedsSnapshot(candidate.exact_post())
        };
        Ok(Some(RefreshPlace { place, state }))
    }

    fn author_head(&self) -> Result<(u64, &str, &[u8; 32]), RefreshError> {
        let seq = checked_seq(self.author_seq)?;
        let rev = self.author_rev.as_deref().ok_or(RefreshError::Unavailable)?;
        let digest = self
            .author_digest
            .as_deref()
            .and_then(|digest| digest.try_into().ok())
            .ok_or(RefreshError::Unavailable)?;
        Ok((seq, rev, digest))
    }

    fn current_state(&self, audience: &SpaceGeneration, candidate: &Candidate) -> Result<RefreshState, RefreshError> {
        let (seq, rev, digest) = self.author_head()?;
        match (self.retention.as_deref(), self.locator.as_deref(), self.retained_seq) {
            (Some("never"), None, None) => Ok(RefreshState::NeedsRetention(candidate.exact_post())),
            (Some("retained"), Some(locator), Some(retained_seq)) => Ok(RefreshState::Retained {
                body: BodyRef::new(
                    audience,
                    &candidate.post.author_did,
                    Post::NSID,
                    candidate.post.rkey.clone(),
                    candidate.cid.clone(),
                    locator,
                )?,
                author: AuthorCheckpoint {
                    seq,
                    head: SnapshotHead {
                        rev: rev.into(),
                        digest: *digest,
                    },
                },
                retained_seq: checked_seq(Some(retained_seq))?,
            }),
            // Legacy evidence cannot authorize serving or rehydrating a body.
            _ => Err(RefreshError::Unavailable),
        }
    }
}

impl Candidate {
    fn proof(&self, world: &VerifiedSceneRepo) -> Option<Proof> {
        let (_, key) = self.admission.uri.rsplit_once('/')?;
        let records = world.records();
        let index = records
            .binary_search_by(|record| (record.collection.as_str(), record.rkey.as_str()).cmp(&(Admission::NSID, key)))
            .ok()?;
        let record = records.get(index)?;
        if record.cid.to_string() != self.admission.cid {
            return None;
        }
        let decision: Admission = atproto_dasl::from_slice(&record.value).ok()?;
        (decision.replaces.is_none()
            && decision.previous_admission.is_none()
            && !decision.extra.contains_key("labels")
            && decision.scene == self.post.space.space_key.as_str()
            && decision.post.cid == self.cid
            && decision.post.uri == self.post.to_string()
            && decision.author == self.post.author_did
            && decision.place.epoch == i64::from(self.admission.place.epoch)
            && u64::try_from(decision.place.seq) == Ok(self.admission.place.seq))
        .then_some(Proof {
            roll: decision.roll.filter(Roll::is_simple),
            npc_grant: decision.npc_grant,
            roll_prompt: decision.roll_prompt,
        })
    }

    fn exact_post(&self) -> ExactPost {
        ExactPost {
            author: self.post.author_did.clone(),
            rkey: self.post.rkey.clone(),
            cid: self.cid.clone(),
        }
    }
}

fn checked_seq(value: Option<i64>) -> Result<u64, RefreshError> {
    value
        .and_then(|seq| seq.try_into().ok())
        .ok_or(RefreshError::Unavailable)
}

// A lookup per exact scoped pin, using indexed existence tests for history.
// Return metadata only. Never fetch an author's body to classify a place.
async fn observe_posts(
    conn: &mut PgConnection,
    space: &str,
    generation: &str,
    candidates: &[Candidate],
) -> Result<Vec<PostObservation>, Error> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let repos: Vec<_> = candidates.iter().map(|p| p.post.author_did.as_str()).collect();
    let rkeys: Vec<_> = candidates.iter().map(|p| p.post.rkey.as_str()).collect();
    let cids: Vec<_> = candidates.iter().map(|p| p.cid.as_str()).collect();
    let rows = sqlx::query_as(
        "SELECT EXISTS (
            SELECT 1 FROM projection.private_removals r WHERE r.space=$1 AND r.generation=$2
              AND r.collection=$3 AND (r.repo,r.rkey)=(w.repo,w.rkey)
         ) AS removed, EXISTS (
            SELECT 1 FROM projection.private_current c WHERE c.space=$1 AND c.generation=$2
              AND c.collection=$3 AND (c.repo,c.rkey,c.cid)=(w.repo,w.rkey,w.cid)
         ) AS is_current, EXISTS (
            SELECT 1 FROM projection.private_versions history WHERE history.space=$1 AND history.generation=$2
              AND history.collection=$3 AND (history.repo,history.rkey)=(w.repo,w.rkey) AND history.cid<>w.cid
         ) AS ambiguous, v.retention, v.payload AS locator, v.retained_seq,
             h.archive_seq AS author_seq, h.rev AS author_rev, h.digest AS author_digest
         FROM unnest($4::text[],$5::text[],$6::text[]) WITH ORDINALITY AS w(repo,rkey,cid,ordinal)
         LEFT JOIN projection.private_versions v ON v.space=$1 AND v.generation=$2 AND v.collection=$3
             AND (v.repo,v.rkey,v.cid)=(w.repo,w.rkey,w.cid)
         LEFT JOIN projection.private_heads h ON h.space=$1 AND h.generation=$2 AND h.repo=w.repo
         ORDER BY w.ordinal",
    )
    .bind(space)
    .bind(generation)
    .bind(Post::NSID)
    .bind(repos)
    .bind(rkeys)
    .bind(cids)
    .fetch_all(conn)
    .await
    .map_err(db)?;
    if rows.len() != candidates.len() {
        return Err(Error::Unavailable);
    }
    Ok(rows)
}

async fn post_bodies(
    conn: &mut PgConnection,
    audience: &SpaceGeneration,
    space: &str,
    generation: &str,
    candidates: Vec<Candidate>,
) -> Result<Vec<(Place, Option<BodyRef>)>, Error> {
    let observations = observe_posts(conn, space, generation, &candidates).await?;
    candidates
        .iter()
        .zip(observations)
        .filter_map(|(candidate, observation)| observation.place(audience, candidate).transpose())
        .take(PAGE_SIZE + 1)
        .map(|place| {
            let RefreshPlace { place, state } = place.map_err(|_| Error::Unavailable)?;
            match state {
                RefreshState::Tombstone => Ok((place, None)),
                RefreshState::Retained { body, .. } => Ok((place, Some(body))),
                RefreshState::NeedsSnapshot(_) | RefreshState::NeedsRetention(_) => Err(Error::Unavailable),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
