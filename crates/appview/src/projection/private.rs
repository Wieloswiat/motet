//! The restricted private index is derived only from authenticated archive evidence.

use std::collections::{BTreeMap, BTreeSet};

use atproto_space::set_hash::{LtHash, SetHash as _, record_element_bytes};
use sqlx::PgConnection;

use super::ProjectionError;
use crate::archive::private::{
    Locator, RecordAddress, RecordPin, RepoScope, RepoState, SnapshotEvidence, SnapshotHead,
};
use crate::private_spaces::snapshot::{MAX_RECORDS, VerifiedSceneRepo};

pub(super) mod selective;

// Stop at the boundary: SQL diagnostics can include private key values.
fn db(_: sqlx::Error) -> ProjectionError {
    ProjectionError::PrivateDb
}

async fn load_current(conn: &mut PgConnection, scope: &RepoScope) -> Result<RepoState, ProjectionError> {
    let mut state = RepoState::empty(scope.clone());
    let space = scope.space.space_ref();
    let generation = scope.generation.to_string();
    let head: Option<(String, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT rev, digest, archive_seq FROM private_heads WHERE space=$1 AND generation=$2 AND repo=$3",
    )
    .bind(&space)
    .bind(&generation)
    .bind(&scope.repo)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    if let Some((rev, digest, seq)) = head {
        state.head = Some((
            seq.try_into().map_err(|_| ProjectionError::PrivateState)?,
            SnapshotHead {
                rev,
                digest: digest.try_into().map_err(|_| ProjectionError::PrivateState)?,
            },
        ));
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT collection, rkey, cid FROM private_current \
         WHERE space = $1 AND generation = $2 AND repo = $3 LIMIT $4",
    )
    .bind(&space)
    .bind(&generation)
    .bind(&scope.repo)
    .bind(i64::try_from(MAX_RECORDS + 1).map_err(|_| ProjectionError::PrivateState)?)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    if rows.len() > MAX_RECORDS {
        return Err(ProjectionError::PrivateState);
    }
    state.current = rows
        .into_iter()
        .map(|(collection, rkey, cid)| (RecordAddress { collection, rkey }, cid))
        .collect();
    if !state.head.as_ref().map_or_else(
        || state.current.is_empty(),
        |(_, head)| matches_digest(&state.current, &head.digest),
    ) {
        return Err(ProjectionError::PrivateState);
    }
    Ok(state)
}

pub(super) async fn plan(
    conn: &mut PgConnection,
    scope: &RepoScope,
    snapshot: &VerifiedSceneRepo,
) -> Result<RepoState, ProjectionError> {
    let mut state = load_current(conn, scope).await?;
    let mut collections = Vec::new();
    let mut rkeys = Vec::new();
    let mut cids = Vec::new();
    for record in snapshot.records() {
        let pin = RecordPin::from_record(record);
        if state.current.get(&pin.address) != Some(&pin.cid) {
            collections.push(pin.address.collection);
            rkeys.push(pin.address.rkey);
            cids.push(pin.cid);
        }
    }
    if !collections.is_empty() {
        let hits: Vec<(String, String, String, Vec<u8>)> = sqlx::query_as(
            "SELECT v.collection, v.rkey, v.cid, v.payload FROM private_versions v \
             JOIN unnest($4::text[], $5::text[], $6::text[]) AS want(collection, rkey, cid) \
             USING (collection, rkey, cid) WHERE v.space = $1 AND v.generation = $2 AND v.repo = $3
               AND v.retention = 'legacy'",
        )
        .bind(scope.space.space_ref())
        .bind(scope.generation.to_string())
        .bind(&scope.repo)
        .bind(collections)
        .bind(rkeys)
        .bind(cids)
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
        for (collection, rkey, cid, payload) in hits {
            state.known.insert(
                RecordPin {
                    address: RecordAddress { collection, rkey },
                    cid,
                },
                Locator::from_bytes(&payload)?,
            );
        }
    }
    Ok(state)
}

fn matches_digest(current: &BTreeMap<RecordAddress, String>, digest: &[u8; 32]) -> bool {
    let mut actual = LtHash::empty();
    for (address, cid) in current {
        actual.add(&record_element_bytes(&address.collection, &address.rkey, cid));
    }
    actual.digest().as_slice() == digest
}

pub(super) async fn apply(
    conn: &mut PgConnection,
    position: i64,
    scope: &RepoScope,
    evidence: &SnapshotEvidence,
    locator: Locator,
) -> Result<(), ProjectionError> {
    let state = load_current(conn, scope).await?;
    check_delta(
        state,
        evidence.previous.as_ref(),
        &evidence.head,
        &evidence.removed,
        evidence.versions.iter().map(|record| &record.pin),
    )?;
    remove_addresses(conn, scope, position, &evidence.head, &evidence.removed).await?;
    let space = scope.space.space_ref();
    let generation = scope.generation.to_string();
    for record in &evidence.versions {
        let pin = &record.pin;
        let decision = record.decision()?;
        let same_payload: Option<bool> = sqlx::query_scalar(
            "INSERT INTO private_versions AS v (space, generation, repo, collection, rkey, cid, payload, decision, retention) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'legacy') \
             ON CONFLICT (space, generation, repo, collection, rkey, cid) DO UPDATE SET payload = v.payload \
             WHERE v.retention = 'legacy' AND v.payload = excluded.payload AND v.decision IS NOT DISTINCT FROM excluded.decision \
             RETURNING true",
        )
        .bind(&space)
        .bind(&generation)
        .bind(&scope.repo)
        .bind(&pin.address.collection)
        .bind(&pin.address.rkey)
        .bind(&pin.cid)
        .bind(record.payload.bytes().as_slice())
        .bind(decision)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
        if same_payload.is_none() {
            return Err(ProjectionError::PrivateState);
        }
        set_current(conn, scope, pin).await?;
    }
    write_head(conn, scope, &evidence.head, position, 2, locator).await
}

async fn remove_addresses(
    conn: &mut PgConnection,
    scope: &RepoScope,
    position: i64,
    head: &SnapshotHead,
    removed: &[RecordAddress],
) -> Result<(), ProjectionError> {
    let space = scope.space.space_ref();
    let generation = scope.generation.to_string();
    for address in removed {
        sqlx::query(
            "DELETE FROM private_current WHERE space=$1 AND generation=$2 AND repo=$3 AND collection=$4 AND rkey=$5",
        )
        .bind(&space)
        .bind(&generation)
        .bind(&scope.repo)
        .bind(&address.collection)
        .bind(&address.rkey)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
        sqlx::query(
            "INSERT INTO private_removals (space, generation, repo, collection, rkey, last_removed_rev, last_removed_seq) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (space, generation, repo, collection, rkey) DO UPDATE \
             SET last_removed_rev = excluded.last_removed_rev, last_removed_seq = excluded.last_removed_seq",
        )
        .bind(&space)
        .bind(&generation)
        .bind(&scope.repo)
        .bind(&address.collection)
        .bind(&address.rkey)
        .bind(&head.rev)
        .bind(position)
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    }
    Ok(())
}

async fn set_current(conn: &mut PgConnection, scope: &RepoScope, pin: &RecordPin) -> Result<(), ProjectionError> {
    let space = scope.space.space_ref();
    let generation = scope.generation.to_string();
    sqlx::query(
        "INSERT INTO private_current (space, generation, repo, collection, rkey, cid) VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (space, generation, repo, collection, rkey) DO UPDATE SET cid = excluded.cid",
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
    Ok(())
}

async fn write_head(
    conn: &mut PgConnection,
    scope: &RepoScope,
    head: &SnapshotHead,
    position: i64,
    format: i16,
    locator: Locator,
) -> Result<(), ProjectionError> {
    let space = scope.space.space_ref();
    let generation = scope.generation.to_string();
    sqlx::query(
        "INSERT INTO private_heads (space, generation, repo, rev, digest, archive_seq, evidence_format, evidence) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (space, generation, repo) DO UPDATE SET rev = excluded.rev, digest = excluded.digest, \
         archive_seq = excluded.archive_seq, evidence_format = excluded.evidence_format, evidence = excluded.evidence",
    )
    .bind(&space)
    .bind(&generation)
    .bind(&scope.repo)
    .bind(&head.rev)
    .bind(head.digest.as_slice())
    .bind(position)
    .bind(format)
    .bind(locator.bytes().as_slice())
    .execute(&mut *conn)
    .await
    .map_err(db)?;
    Ok(())
}

fn check_delta<'a>(
    mut state: RepoState,
    expected: Option<&SnapshotHead>,
    head: &SnapshotHead,
    removed: &[RecordAddress],
    versions: impl ExactSizeIterator<Item = &'a RecordPin>,
) -> Result<(), ProjectionError> {
    let previous = state.head.as_ref().map(|(_, head)| head);
    if previous != expected
        || previous.is_some_and(|prior| prior.rev >= head.rev)
        || versions.len() > MAX_RECORDS
        || removed.len() > MAX_RECORDS
    {
        return Err(ProjectionError::PrivateState);
    }
    let mut edited = BTreeSet::new();
    for address in removed {
        if !edited.insert(address) || state.current.remove(address).is_none() {
            return Err(ProjectionError::PrivateState);
        }
    }
    for pin in versions {
        if !edited.insert(&pin.address) || state.current.get(&pin.address) == Some(&pin.cid) {
            return Err(ProjectionError::PrivateState);
        }
        state.current.insert(pin.address.clone(), pin.cid.clone());
    }
    if state.current.len() > MAX_RECORDS || !matches_digest(&state.current, &head.digest) {
        return Err(ProjectionError::PrivateState);
    }
    Ok(())
}
