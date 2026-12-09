//! Replay the same retention checks used before staging any body.

use motet_lexicons::{Record as _, at_motet_pilot_post::Post};
use motet_log::Seq;
use sqlx::PgConnection;

use super::{check_delta, db, load_current, remove_addresses, set_current, write_head};
use crate::archive::private::selective::{Checkpoint, Evidence, RetentionFacts, require_author};
use crate::archive::private::{Locator, PrivateArchiveError, RecordPin, RepoScope, RepoState, SnapshotHead};
use crate::projection::{ProjectionError, private_scene};

pub(crate) struct RetentionPermit {
    scope: RepoScope,
    facts: RetentionFacts,
}

impl RetentionPermit {
    pub(crate) fn into_parts(self) -> (RepoScope, RetentionFacts) {
        (self.scope, self.facts)
    }
}

pub(crate) enum RetentionPlan {
    New(Box<RetentionPermit>),
    Already { seq: Seq, locator: Locator },
}

enum Status {
    Never,
    Retained { seq: Seq, locator: Locator },
}

fn denied() -> ProjectionError {
    PrivateArchiveError::Retention.into()
}

pub(in crate::projection) async fn plan_snapshot(
    conn: &mut PgConnection,
    scope: &RepoScope,
) -> Result<RepoState, ProjectionError> {
    require_author(scope)?;
    load_current(conn, scope).await
}

pub(in crate::projection) async fn plan_retention(
    conn: &mut PgConnection,
    scope: &RepoScope,
    pin: RecordPin,
    expected: &SnapshotHead,
) -> Result<RetentionPlan, ProjectionError> {
    let (facts, status) = observe(conn, scope, pin, expected).await?;
    Ok(match status {
        Status::Never => RetentionPlan::New(Box::new(RetentionPermit {
            scope: scope.clone(),
            facts,
        })),
        Status::Retained { seq, locator } => RetentionPlan::Already { seq, locator },
    })
}

pub(in crate::projection) async fn apply(
    conn: &mut PgConnection,
    position: i64,
    scope: &RepoScope,
    evidence: &Evidence,
    locator: Locator,
) -> Result<(), ProjectionError> {
    require_author(scope)?;
    match evidence {
        Evidence::AuthorSnapshot(snapshot) => {
            if snapshot.versions.iter().any(|pin| pin.address.collection != Post::NSID)
                || snapshot.removed.iter().any(|address| address.collection != Post::NSID)
            {
                return Err(ProjectionError::PrivateState);
            }
            check_delta(
                load_current(conn, scope).await?,
                snapshot.previous.as_ref(),
                &snapshot.head,
                &snapshot.removed,
                snapshot.versions.iter(),
            )?;
            remove_addresses(conn, scope, position, &snapshot.head, &snapshot.removed).await?;
            let space = scope.space.space_ref();
            let generation = scope.generation.to_string();
            for pin in &snapshot.versions {
                sqlx::query(
                    "INSERT INTO private_versions (space, generation, repo, collection, rkey, cid, retention)
                     VALUES ($1, $2, $3, $4, $5, $6, 'never') ON CONFLICT DO NOTHING",
                )
                .bind(&space)
                .bind(&generation)
                .bind(&scope.repo)
                .bind(&pin.address.collection)
                .bind(&pin.address.rkey)
                .bind(&pin.cid)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
                set_current(conn, scope, pin).await?;
            }
            write_head(conn, scope, &snapshot.head, position, 3, locator).await
        }
        Evidence::RetainBody(body) => {
            let (current, status) = observe(conn, scope, body.facts.pin.clone(), &body.facts.author.head).await?;
            if current != body.facts || !matches!(status, Status::Never) {
                return Err(denied());
            }
            let pin = &body.facts.pin;
            let result = sqlx::query(
                "UPDATE private_versions SET retention='retained', payload=$7, retained_seq=$8
                 WHERE space=$1 AND generation=$2 AND repo=$3 AND collection=$4 AND rkey=$5 AND cid=$6
                   AND retention='never'",
            )
            .bind(scope.space.space_ref())
            .bind(scope.generation.to_string())
            .bind(&scope.repo)
            .bind(&pin.address.collection)
            .bind(&pin.address.rkey)
            .bind(&pin.cid)
            .bind(body.payload.bytes().as_slice())
            .bind(position)
            .execute(conn)
            .await
            .map_err(db)?;
            if result.rows_affected() != 1 {
                return Err(ProjectionError::PrivateState);
            }
            Ok(())
        }
    }
}

async fn observe(
    conn: &mut PgConnection,
    scope: &RepoScope,
    pin: RecordPin,
    expected: &SnapshotHead,
) -> Result<(RetentionFacts, Status), ProjectionError> {
    require_author(scope)?;
    if pin.address.collection != Post::NSID {
        return Err(denied());
    }
    let space_ref = scope.space.space_ref();
    let generation = scope.generation.to_string();
    let author = checkpoint(conn, &space_ref, &generation, &scope.repo).await?;
    if &author.head != expected {
        return Err(denied());
    }
    let status = exact_author_pin(conn, &space_ref, &generation, &scope.repo, &pin).await?;
    let world = checkpoint(conn, &space_ref, &generation, &scope.space.authority).await?;
    let admission = private_scene::retention_admission(conn, &space_ref, &generation, &scope.repo, &pin)
        .await
        .map_err(|_| ProjectionError::PrivateState)?
        .ok_or_else(denied)?;
    Ok((
        RetentionFacts {
            author,
            world,
            pin,
            admission,
        },
        status,
    ))
}

async fn checkpoint(
    conn: &mut PgConnection,
    space: &str,
    generation: &str,
    repo: &str,
) -> Result<Checkpoint, ProjectionError> {
    let row: Option<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT rev, digest, archive_seq FROM private_heads WHERE space=$1 AND generation=$2 AND repo=$3",
    )
    .bind(space)
    .bind(generation)
    .bind(repo)
    .fetch_optional(conn)
    .await
    .map_err(db)?;
    let (rev, digest, position) = row.ok_or_else(denied)?;
    Ok(Checkpoint {
        seq: position.try_into().map_err(|_| ProjectionError::PrivateState)?,
        head: SnapshotHead {
            rev,
            digest: digest.try_into().map_err(|_| ProjectionError::PrivateState)?,
        },
    })
}

async fn exact_author_pin(
    conn: &mut PgConnection,
    space: &str,
    generation: &str,
    repo: &str,
    pin: &RecordPin,
) -> Result<Status, ProjectionError> {
    let row: Option<(String, Option<Vec<u8>>, Option<i64>)> = sqlx::query_as(
        "SELECT v.retention, v.payload, v.retained_seq
         FROM private_current c JOIN private_versions v USING (space,generation,repo,collection,rkey,cid)
         WHERE c.space=$1 AND c.generation=$2 AND c.repo=$3 AND c.collection=$4 AND c.rkey=$5 AND c.cid=$6
           AND NOT EXISTS (
               SELECT 1 FROM private_removals r
               WHERE (r.space,r.generation,r.repo,r.collection,r.rkey)=($1,$2,$3,$4,$5)
           ) AND NOT EXISTS (
               SELECT 1 FROM private_versions h
               WHERE (h.space,h.generation,h.repo,h.collection,h.rkey)=($1,$2,$3,$4,$5) AND h.cid<>$6
           )",
    )
    .bind(space)
    .bind(generation)
    .bind(repo)
    .bind(&pin.address.collection)
    .bind(&pin.address.rkey)
    .bind(&pin.cid)
    .fetch_optional(conn)
    .await
    .map_err(db)?;
    match row.ok_or_else(denied)? {
        (status, None, None) if status == "never" => Ok(Status::Never),
        (status, Some(locator), Some(seq)) if status == "retained" => Ok(Status::Retained {
            seq: seq.try_into().map_err(|_| ProjectionError::PrivateState)?,
            locator: Locator::from_bytes(&locator)?,
        }),
        _ => Err(denied()),
    }
}
