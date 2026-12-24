use std::time::Instant;

use uuid::Uuid;

use super::*;
use crate::auth::scene_continuation::{Choice, Phase, Purpose, Stamp};

const CHOICE_PURPOSE: &[u8; 28] = b"motet/member-scene-choice\0\0\0";
const CALLBACK_PURPOSE: &[u8; 28] = b"motet/oauth/scene-callback\0\0";

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    purpose: Purpose,
    status: Phase,
    authorization_nonce: Option<Uuid>,
    sealed: Vec<u8>,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
}

pub(in crate::auth) struct SceneSlot {
    pub stamp: Stamp,
    pub authorization: Option<Uuid>,
    pub choice: Choice,
    pub deadline: Instant,
}

impl SessionStore {
    pub(in crate::auth) async fn scene_slot(&self, session: &SessionRef) -> Result<Option<SceneSlot>, StoreError> {
        let started = Instant::now();
        let row: Option<Row> = sqlx::query_as(
            "SELECT c.id, c.purpose, c.status, c.authorization_nonce, c.sealed, c.expires_at, clock_timestamp() AS now \
             FROM service.members_scene_continuations c JOIN service.oauth_sessions s ON s.id = c.session_id \
             WHERE c.session_id = $1 AND c.expires_at > clock_timestamp() AND s.expires_at > clock_timestamp() \
             AND NOT s.revoked AND NOT s.refreshing",
        )
        .bind(session.as_bytes())
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let Ok(remaining) = (row.expires_at - row.now).to_std() else {
            return Ok(None);
        };
        let Some(deadline) = started.checked_add(remaining) else {
            return Ok(None);
        };
        if deadline <= Instant::now() {
            return Ok(None);
        }
        let choice = self.open(CHOICE_PURPOSE, &choice_key(session, row.id), row.sealed)?;
        Ok(Some(SceneSlot {
            stamp: Stamp {
                id: row.id,
                purpose: row.purpose,
                status: row.status,
            },
            authorization: row.authorization_nonce,
            choice,
            deadline,
        }))
    }

    pub(in crate::auth) async fn begin_scene_slot(
        &self,
        session: &SessionRef,
        stamp: Stamp,
        choice: &Choice,
        deadline: Instant,
    ) -> Result<bool, StoreError> {
        let Some(mut tx) = self.lock_session(&session.0).await? else {
            return Ok(false);
        };
        let Some(expiry) = store_deadline(&mut tx, deadline).await? else {
            return Ok(false);
        };
        let sealed = self.seal(CHOICE_PURPOSE, &choice_key(session, stamp.id), choice)?;
        let result = sqlx::query(
            "INSERT INTO service.members_scene_continuations AS c (session_id, id, expires_at, purpose, status, sealed) \
             SELECT id, $2, LEAST(expires_at, $3), $4, $5, $6 \
             FROM service.oauth_sessions WHERE id = $1 AND NOT revoked AND NOT refreshing AND expires_at > clock_timestamp() AND $3 > clock_timestamp() \
             ON CONFLICT (session_id) DO UPDATE SET id = EXCLUDED.id, expires_at = EXCLUDED.expires_at, \
             purpose = EXCLUDED.purpose, status = EXCLUDED.status, authorization_nonce = NULL, sealed = EXCLUDED.sealed \
             WHERE c.expires_at <= clock_timestamp()",
        )
        .bind(session.as_bytes()).bind(stamp.id).bind(expiry).bind(stamp.purpose).bind(stamp.status).bind(sealed)
        .execute(&mut *tx).await?;
        tx.commit().await?;
        let inserted = result.rows_affected() == 1;
        if inserted {
            // Do not lock other sessions while holding this session's lock.
            if self.prune_scene_slots().await.is_err() {
                tracing::debug!("could not prune expired member scene choices");
            }
        }
        Ok(inserted)
    }

    async fn prune_scene_slots(&self) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM service.members_scene_continuations WHERE session_id IN ( \
             SELECT session_id FROM service.members_scene_continuations WHERE expires_at <= clock_timestamp() \
             ORDER BY expires_at LIMIT 32 FOR UPDATE SKIP LOCKED)",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The opener's receipt starts the selection window, bounded by the login.
    /// Switching to Post rotates its id without renewing that window.
    pub(in crate::auth) async fn replace_scene_slot(
        &self,
        session: &SessionRef,
        expected: Stamp,
        replacement: Stamp,
        choice: &Choice,
        deadline: Instant,
    ) -> Result<bool, StoreError> {
        let Some(mut tx) = self.lock_session(&session.0).await? else {
            return Ok(false);
        };
        let Some(expiry) = store_deadline(&mut tx, deadline).await? else {
            return Ok(false);
        };
        let sealed = self.seal(CHOICE_PURPOSE, &choice_key(session, replacement.id), choice)?;
        let result = sqlx::query(
            "UPDATE service.members_scene_continuations c SET id = $5, purpose = $6, status = $7, sealed = $8, \
             expires_at = LEAST(CASE WHEN c.status = 'opening' THEN s.expires_at ELSE c.expires_at END, $9) \
             FROM service.oauth_sessions s WHERE c.session_id = $1 AND c.id = $2 AND c.purpose = $3 AND c.status = $4 \
             AND c.expires_at > clock_timestamp() AND s.id = c.session_id AND s.expires_at > clock_timestamp() \
             AND NOT s.revoked AND NOT s.refreshing",
        )
        .bind(session.as_bytes())
        .bind(expected.id)
        .bind(expected.purpose)
        .bind(expected.status)
        .bind(replacement.id)
        .bind(replacement.purpose)
        .bind(replacement.status)
        .bind(sealed)
        .bind(expiry)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    pub(in crate::auth) async fn cancel_scene_slot(
        &self,
        session: &SessionRef,
        expected: Stamp,
    ) -> Result<bool, StoreError> {
        let Some(mut tx) = self.lock_session(&session.0).await? else {
            return Ok(false);
        };
        let result = sqlx::query(
            "DELETE FROM service.members_scene_continuations c USING service.oauth_sessions s \
             WHERE c.session_id = $1 AND c.id = $2 AND c.purpose = $3 AND c.status = $4 AND c.expires_at > clock_timestamp() \
             AND s.id = c.session_id AND s.expires_at > clock_timestamp() AND NOT s.revoked AND NOT s.refreshing",
        )
        .bind(session.as_bytes()).bind(expected.id).bind(expected.purpose).bind(expected.status)
        .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    pub(in crate::auth) async fn mark_scene_slot(
        &self,
        session: &SessionRef,
        expected: Stamp,
        from: Option<Uuid>,
        phase: Phase,
        to: Option<Uuid>,
        generation: i64,
    ) -> Result<bool, StoreError> {
        let Some(mut tx) = self.lock_session(&session.0).await? else {
            return Ok(false);
        };
        let changed = transition(&mut tx, session, expected, from, phase, to, generation).await?;
        tx.commit().await?;
        Ok(changed)
    }

    pub(in crate::auth) async fn install_scene_consent<T: Serialize + Sync>(
        &self,
        session: &SessionRef,
        expected: Stamp,
        nonce: Uuid,
        generation: i64,
        grant: &T,
    ) -> Result<bool, StoreError> {
        let sealed = self.seal(SESSION_PURPOSE, &session.0, grant)?;
        let Some(mut tx) = self.lock_session(&session.0).await? else {
            return Ok(false);
        };
        // Logout deletes the session and cascades to its choice. Take those
        // row locks in the same order, and roll back the grant if the CAS fails.
        if !Self::write_consent_grant(&mut tx, &session.0, generation, sealed).await? {
            return Ok(false);
        }
        let installed_generation = generation.checked_add(1).ok_or(StoreError::Generation)?;
        if !transition(
            &mut tx,
            session,
            expected,
            Some(nonce),
            Phase::Ready,
            None,
            installed_generation,
        )
        .await?
        {
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }

    pub(in crate::auth) async fn store_scene_pending<T: Serialize + Sync>(
        &self,
        state: &str,
        session: &SessionRef,
        binding: &str,
        value: &T,
        expiry: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.store_pending_for(
            CALLBACK_PURPOSE,
            state,
            callback_binding(session, binding),
            value,
            expiry,
        )
        .await
    }

    pub(in crate::auth) async fn consume_scene_pending<T: DeserializeOwned>(
        &self,
        state: &str,
        session: &SessionRef,
        binding: &str,
    ) -> Result<Option<T>, StoreError> {
        self.consume_pending_for(CALLBACK_PURPOSE, state, callback_binding(session, binding))
            .await
    }
}

fn callback_binding(session: &SessionRef, cookie: &str) -> RowId {
    // The provider bounce may arrive after the browser switched accounts.
    let mut hash = Sha256::new_with_prefix(CALLBACK_PURPOSE);
    hash.update(session.as_bytes());
    hash.update(cookie.as_bytes());
    hash.finalize().into()
}

async fn transition(
    tx: &mut Transaction<'_, Postgres>,
    session: &SessionRef,
    expected: Stamp,
    from: Option<Uuid>,
    phase: Phase,
    to: Option<Uuid>,
    generation: i64,
) -> Result<bool, StoreError> {
    let changed = sqlx::query(
        "UPDATE service.members_scene_continuations c SET status = $5, authorization_nonce = $6 FROM service.oauth_sessions s \
             WHERE c.session_id = $1 AND c.id = $2 AND c.purpose = $3 AND c.status = $4 AND c.expires_at > clock_timestamp() \
             AND c.authorization_nonce IS NOT DISTINCT FROM $7 AND s.id = c.session_id AND s.generation = $8 \
             AND s.expires_at > clock_timestamp() AND NOT s.revoked AND NOT s.refreshing",
    )
    .bind(session.as_bytes()).bind(expected.id).bind(expected.purpose).bind(expected.status)
    .bind(phase).bind(to).bind(from).bind(generation)
    .execute(&mut **tx).await?;
    Ok(changed.rows_affected() == 1)
}

fn choice_key(session: &SessionRef, id: Uuid) -> RowId {
    let mut digest = Sha256::new();
    digest.update(session.as_bytes());
    digest.update(id.as_bytes());
    digest.finalize().into()
}

async fn store_deadline(
    tx: &mut Transaction<'_, Postgres>,
    deadline: Instant,
) -> Result<Option<DateTime<Utc>>, StoreError> {
    // Pair the earlier DB sample with the remaining time *after* the trip.
    // Applying a duration sampled before the query would extend the observation.
    let sample: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    Ok(chrono::Duration::from_std(remaining)
        .ok()
        .filter(|duration| !duration.is_zero())
        .and_then(|duration| sample.checked_add_signed(duration)))
}
