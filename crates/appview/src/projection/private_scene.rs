//! Read plans for exactly one authorized members-scene generation.

use std::collections::{BTreeMap, BTreeSet};

use atproto_space::{RecordUri, SpaceUri};
use motet_lexicons::Record as _;
use motet_lexicons::{
    at_motet_pilot_admission::Admission, at_motet_pilot_closing::Closing, at_motet_pilot_post::Post,
    at_motet_pilot_scene::Scene,
};
use motet_rules::world::Place;
use sqlx::{PgConnection, PgPool, types::Json};

use crate::archive::private::evidence::WorldDecision;
use crate::archive::private::selective::Admission as AdmissionPin;
use crate::archive::private::{Locator, RecordAddress, RecordPin, RepoScope, SnapshotHead};
use crate::private_spaces::access::SpaceGeneration;

// A ceiling on World decision history examined, not just on replies returned.
const DECISION_LIMIT: i64 = 512;
const PAGE_SIZE: usize = 16;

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

pub(crate) enum EmptyPlan {
    Current(BodyRef),
    Nonempty,
    Stale,
}

/// Accept only the scoped World head just authenticated by the coordinator.
/// A historical decision means the empty-only reader cannot interpret this scene.
pub(crate) async fn plan_empty(
    pool: &PgPool,
    audience: &SpaceGeneration,
    expected: &SnapshotHead,
) -> Result<EmptyPlan, Error> {
    let (current, cid, locator, decisions): (bool, Option<String>, Option<Vec<u8>>, bool) = sqlx::query_as(
        "SELECT (h.rev,h.digest)=($6,$7), c.cid, v.payload, EXISTS (
            SELECT 1 FROM projection.private_versions d
            WHERE (d.space,d.generation,d.repo)=(h.space,h.generation,h.repo)
              AND d.collection IN ($8,$9)
         )
         FROM projection.private_heads h
         LEFT JOIN projection.private_current c
           ON (c.space,c.generation,c.repo)=(h.space,h.generation,h.repo)
           AND (c.collection,c.rkey)=($4,$5)
           AND NOT EXISTS (
              SELECT 1 FROM projection.private_removals r
              WHERE (r.space,r.generation,r.repo,r.collection,r.rkey)=
                    (c.space,c.generation,c.repo,c.collection,c.rkey)
           )
         LEFT JOIN projection.private_versions v
           ON (v.space,v.generation,v.repo,v.collection,v.rkey,v.cid)=
              (c.space,c.generation,c.repo,c.collection,c.rkey,c.cid)
         WHERE (h.space,h.generation,h.repo)=($1,$2,$3)",
    )
    .bind(audience.space.space_ref())
    .bind(audience.generation.to_string())
    .bind(&audience.space.authority)
    .bind(Scene::NSID)
    .bind(&audience.space.key)
    .bind(&expected.rev)
    .bind(expected.digest.as_slice())
    .bind(Admission::NSID)
    .bind(Closing::NSID)
    .fetch_optional(pool)
    .await
    .map_err(db)?
    .ok_or(Error::Unavailable)?;
    if !current {
        return Ok(EmptyPlan::Stale);
    }
    let scene = BodyRef::new(
        audience,
        &audience.space.authority,
        Scene::NSID,
        audience.space.key.clone(),
        cid.ok_or(Error::Unavailable)?,
        &locator.ok_or(Error::Unavailable)?,
    )?;
    if decisions {
        return Ok(EmptyPlan::Nonempty);
    }
    Ok(EmptyPlan::Current(scene))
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
    let mut tx = pool.begin().await.map_err(db)?;
    sqlx::raw_sql(
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
         SET LOCAL statement_timeout = '2s'; SET LOCAL search_path TO projection",
    )
    .execute(&mut *tx)
    .await
    .map_err(db)?;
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
        if after.is_some_and(|after| place <= after) {
            continue;
        }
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
    Ok(out)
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
    let mut matched = None;
    for candidate in decisions(conn, &space, space_ref, generation, None).await? {
        if candidate.post.author_did == author && candidate.post.rkey == pin.address.rkey && candidate.cid == pin.cid {
            if candidate.closed || matched.is_some() {
                return Ok(None);
            }
            matched = Some(candidate.admission);
        }
    }
    Ok(matched)
}

fn place(epoch: u64, seq: u64) -> Result<Place, Error> {
    Ok(Place {
        epoch: epoch.try_into().map_err(|_| Error::Unavailable)?,
        seq,
    })
}

type PostRow = (bool, bool, bool, Option<Vec<u8>>);

// Resolve the bounded candidate set in one query. Address-scoped existence of
// another CID stops on the first hit; no history counts or record body reads.
async fn post_bodies(
    conn: &mut PgConnection,
    audience: &SpaceGeneration,
    space: &str,
    generation: &str,
    candidates: Vec<Candidate>,
) -> Result<Vec<(Place, Option<BodyRef>)>, Error> {
    let repos: Vec<_> = candidates.iter().map(|p| p.post.author_did.as_str()).collect();
    let rkeys: Vec<_> = candidates.iter().map(|p| p.post.rkey.as_str()).collect();
    let cids: Vec<_> = candidates.iter().map(|p| p.cid.as_str()).collect();
    let rows: Vec<PostRow> = sqlx::query_as(
        "SELECT EXISTS (
            SELECT 1 FROM projection.private_removals r WHERE r.space=$1 AND r.generation=$2
              AND r.collection=$3 AND (r.repo,r.rkey)=(w.repo,w.rkey)
         ), EXISTS (
            SELECT 1 FROM projection.private_current c WHERE c.space=$1 AND c.generation=$2
              AND c.collection=$3 AND (c.repo,c.rkey,c.cid)=(w.repo,w.rkey,w.cid)
         ), EXISTS (
            SELECT 1 FROM projection.private_versions h WHERE h.space=$1 AND h.generation=$2
              AND h.collection=$3 AND (h.repo,h.rkey)=(w.repo,w.rkey) AND h.cid<>w.cid
         ), (
            SELECT v.payload FROM projection.private_versions v WHERE v.space=$1 AND v.generation=$2
              AND v.collection=$3 AND (v.repo,v.rkey,v.cid)=(w.repo,w.rkey,w.cid)
              AND v.retention='retained'
         ) FROM unnest($4::text[],$5::text[],$6::text[]) WITH ORDINALITY AS w(repo,rkey,cid,ordinal)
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
    candidates
        .into_iter()
        .zip(rows)
        .filter_map(|(candidate, (removed, current, ambiguous, locator))| {
            if candidate.closed || removed {
                return Some(Ok((candidate.admission.place, None)));
            }
            // An observed alternate version disqualifies this create-only address.
            if ambiguous {
                return None;
            }
            // An author snapshot may predate the admission. A missing pin is
            // not a verified removal and must not make a page look empty.
            if !current {
                return Some(Err(Error::Unavailable));
            }
            let body = locator.ok_or(Error::Unavailable).and_then(|locator| {
                BodyRef::new(
                    audience,
                    &candidate.post.author_did,
                    Post::NSID,
                    candidate.post.rkey,
                    candidate.cid,
                    &locator,
                )
            });
            Some(body.map(|body| (candidate.admission.place, Some(body))))
        })
        .take(PAGE_SIZE + 1)
        .collect()
}
