//! One explicit reading position per account and scene incarnation. A page read never advances it.

use axum::http::HeaderMap;
use motet_rules::world::Place;
use motet_xrpc::{Caller, XrpcError};
use serde::Serialize;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{MAX_PLAY_SEQUENCE, ReaderError, SceneReadError};
use crate::auth::{
    Server,
    scene_continuation::SceneUse,
    store::{SessionRef, SessionStore},
};
use crate::private_spaces::access::{PrivateResponse, SpaceGeneration};
use crate::private_spaces::read_wire::unavailable;
use crate::projection::private_scene::{RefreshState, RefreshView};

pub(in crate::private_spaces) struct Progress<'a> {
    pub id: Uuid,
    pub actor: &'a str,
    pub mark: Option<Place>,
    pub store: &'a SessionStore,
}

#[derive(Serialize)]
struct Status {
    id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    bookmark: Option<Place>,
}

pub(in crate::private_spaces) struct ProgressReply {
    pub(super) bytes: Vec<u8>,
    pub(super) change: Option<Advance>,
}

pub(super) struct Advance {
    id: Uuid,
    key: [u8; 32],
    place: Place,
    grant_generation: i64,
}

impl Progress<'_> {
    // The existing page plan filters ambiguous placements across the cursor.
    // Start just before the requested place, including sequence zero after recovery.
    pub(super) fn after(&self) -> Option<Place> {
        let Place { epoch, seq } = self.mark?;
        match seq.checked_sub(1) {
            Some(seq) => Some(Place { epoch, seq }),
            None => Some(Place {
                epoch: epoch.checked_sub(1)?,
                seq: u64::MAX,
            }),
        }
    }

    pub(super) async fn prepare(
        self,
        pool: &PgPool,
        session: &SessionRef,
        audience: &SpaceGeneration,
        page: &RefreshView,
    ) -> Result<(PrivateResponse, Option<Advance>), SceneReadError> {
        if let Some(place) = self.mark
            && !page.places.first().is_some_and(|first| {
                first.place == place && matches!(first.state, RefreshState::Retained { .. } | RefreshState::Tombstone)
            })
        {
            return Err(ReaderError::NotFound.into());
        }
        let key = self
            .store
            .progress_id(self.actor, &audience.space.space_ref(), audience.generation);
        let (grant_generation, current) = load(pool, self.store, session, &key).await?;
        let status = Status {
            id: self.id,
            bookmark: current.max(self.mark),
        };
        let change = self.mark.filter(|place| Some(*place) > current).map(|place| Advance {
            id: self.id,
            key,
            place,
            grant_generation,
        });
        let bytes = serde_json::to_vec(&status).map_err(|_| SceneReadError::Unavailable)?;
        Ok((PrivateResponse::new(audience.clone(), bytes), change))
    }
}

async fn load(
    pool: &PgPool,
    store: &SessionStore,
    session: &SessionRef,
    key: &[u8; 32],
) -> Result<(i64, Option<Place>), SceneReadError> {
    let (generation, sealed): (i64, Option<Vec<u8>>) = sqlx::query_as(
        "SELECT generation, (SELECT sealed FROM service.members_scene_progress WHERE key_id = $2)
         FROM service.oauth_sessions WHERE id = $1 AND NOT revoked AND NOT refreshing
         AND expires_at > clock_timestamp()",
    )
    .bind(session.as_bytes())
    .bind(key.as_slice())
    .fetch_optional(pool)
    .await
    .map_err(|_| SceneReadError::Unavailable)?
    .ok_or(ReaderError::Session)?;
    Ok((generation, bookmark(store, key, sealed)?))
}

fn bookmark(store: &SessionStore, key: &[u8; 32], sealed: Option<Vec<u8>>) -> Result<Option<Place>, SceneReadError> {
    let current = sealed
        .map(|bytes| store.open_progress(key, bytes))
        .transpose()
        .map_err(|_| SceneReadError::Unavailable)?;
    if current.is_some_and(|place| place.seq > MAX_PLAY_SEQUENCE) {
        return Err(SceneReadError::Unavailable);
    }
    Ok(current)
}

// Read one bounded page in a single snapshot. Keep gaps for scenes without a
// bookmark so a later mark cannot hide another scene's unread posts.
pub(crate) async fn activity_marks(
    pool: &PgPool,
    store: &SessionStore,
    keys: &[[u8; 32]],
) -> Result<Vec<Option<Place>>, XrpcError> {
    let rows: Vec<Option<Vec<u8>>> = sqlx::query_scalar(
        "SELECT p.sealed FROM unnest($1::bytea[]) WITH ORDINALITY AS k(id, ord)
         LEFT JOIN service.members_scene_progress p ON p.key_id = k.id ORDER BY k.ord",
    )
    .bind(keys)
    .fetch_all(pool)
    .await
    .map_err(|_| unavailable())?;
    if rows.len() != keys.len() {
        return Err(unavailable());
    }
    keys.iter()
        .zip(rows)
        .map(|(key, sealed)| bookmark(store, key, sealed).map_err(|_| unavailable()))
        .collect()
}

impl ProgressReply {
    // No transaction spans remote calls. Only commit after the reader has
    // released these exact bytes and the browser has confirmed the same choice.
    pub(in crate::private_spaces) async fn finish(
        self,
        auth: &Server,
        caller: &Caller,
        headers: &HeaderMap,
        session: SessionRef,
    ) -> Result<Vec<u8>, XrpcError> {
        if let Some(change) = self.change {
            let tx = auth.lock_write_session(caller, headers, session).await?;
            change.commit(tx, auth.members_world_seal(), session).await?;
        }
        Ok(self.bytes)
    }
}

// Check expiry after all row lock waits. A canceled choice or a new
// grant rolls back personal changes and withholds the staged reply.
pub(super) async fn check_choice(
    conn: &mut PgConnection,
    session: SessionRef,
    id: Uuid,
    grant_generation: i64,
    usage: SceneUse,
) -> Result<(), XrpcError> {
    let valid: bool = sqlx::query_scalar(
        "WITH locked AS MATERIALIZED (
             SELECT c.expires_at AS choice_expiry, s.expires_at AS session_expiry
             FROM service.members_scene_continuations c JOIN service.oauth_sessions s ON c.session_id = s.id
             WHERE c.session_id = $1 AND c.id = $2 AND c.status = 'ready'
               AND ($4 OR c.purpose = 'post')
               AND s.generation = $3 AND NOT s.refreshing AND NOT s.revoked FOR SHARE OF c, s
         ) SELECT LEAST(choice_expiry, session_expiry) > clock_timestamp() FROM locked",
    )
    .bind(session.as_bytes())
    .bind(id)
    .bind(grant_generation)
    .bind(matches!(usage, SceneUse::Read))
    .fetch_optional(conn)
    .await
    .map_err(|_| unavailable())?
    .unwrap_or(false);
    if !valid {
        return Err(XrpcError::NotFound);
    }
    Ok(())
}

impl Advance {
    async fn commit(
        &self,
        mut tx: Transaction<'_, Postgres>,
        store: &SessionStore,
        session: SessionRef,
    ) -> Result<(), XrpcError> {
        self.apply(&mut tx, store).await?;
        check_choice(&mut tx, session, self.id, self.grant_generation, SceneUse::Read).await?;
        tx.commit().await.map_err(|_| unavailable())
    }

    async fn apply(&self, conn: &mut PgConnection, store: &SessionStore) -> Result<(), XrpcError> {
        let sealed = store.seal_progress(&self.key, self.place).map_err(|_| unavailable())?;
        let inserted = sqlx::query(
            "INSERT INTO service.members_scene_progress (key_id, sealed) VALUES ($1, $2)
             ON CONFLICT (key_id) DO NOTHING",
        )
        .bind(self.key.as_slice())
        .bind(&sealed)
        .execute(&mut *conn)
        .await
        .map_err(|_| unavailable())?;
        if inserted.rows_affected() != 0 {
            return Ok(());
        }
        // Another device may already have advanced. Compare under the same row
        // lock as the update; never return stale bytes or reveal an unchecked position.
        let previous =
            sqlx::query_scalar("SELECT sealed FROM service.members_scene_progress WHERE key_id = $1 FOR UPDATE")
                .bind(self.key.as_slice())
                .fetch_one(&mut *conn)
                .await
                .map_err(|_| unavailable())?;
        let current = store.open_progress(&self.key, previous).map_err(|_| unavailable())?;
        if current > self.place {
            return Err(unavailable());
        }
        if current < self.place {
            sqlx::query("UPDATE service.members_scene_progress SET sealed = $2 WHERE key_id = $1")
                .bind(self.key.as_slice())
                .bind(sealed)
                .execute(conn)
                .await
                .map_err(|_| unavailable())?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "progress/tests.rs"]
mod tests;
