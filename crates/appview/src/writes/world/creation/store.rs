//! One sealed creation journal, independent of OAuth callback state.

use atproto_identity::plc::Operation;
use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_tenor_reservemembersworld::ReserveMembersWorldOutput;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::store::{SessionRef, SessionStore};

#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Draft {
    pub handle: String,
    pub name: String,
    pub rotation_key: String,
}

#[derive(Deserialize, Serialize)]
struct Binding {
    owner: String,
    session: Vec<u8>,
    // The enabled provider pins the issuer and PDS to the same exact origin.
    provider: String,
    tenor: String,
    endpoint: String,
}

pub(super) struct Current<'a> {
    pub owner: &'a str,
    pub session: SessionRef,
    pub provider: &'a str,
    pub tenor: &'a str,
    pub endpoint: &'a str,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Reserved {
    pub draft: Draft,
    pub receipt: ReserveMembersWorldOutput,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Signed {
    pub reservation: String,
    pub did: String,
    pub handle: String,
    pub genesis: Operation,
    pub fingerprint: [u8; 32],
}

#[derive(Deserialize, Serialize)]
pub(super) struct Created {
    pub world: String,
    pub handle: String,
    pub fingerprint: [u8; 32],
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub(super) enum Phase {
    Preparing,
    Reserving { draft: Draft },
    Reserved { reservation: Reserved },
    Staged { signed: Signed },
    Finishing { signed: Signed },
    Created { created: Created },
}

impl Phase {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Reserving { .. } => "reserving",
            Self::Reserved { .. } => "reserved",
            Self::Staged { .. } => "staged",
            Self::Finishing { .. } => "finishing",
            Self::Created { .. } => "created",
        }
    }

    fn accepts(&self, next: &Self) -> bool {
        matches!(
            (self, next),
            (Self::Preparing, Self::Reserving { .. })
                | (Self::Reserving { .. }, Self::Reserved { .. })
                | (Self::Reserved { .. }, Self::Staged { .. })
                | (Self::Staged { .. }, Self::Finishing { .. })
                | (Self::Finishing { .. }, Self::Created { .. })
        )
    }
}

#[derive(Deserialize, Serialize)]
struct Payload {
    binding: Binding,
    phase: Phase,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    owner: String,
    session_id: Vec<u8>,
    phase: String,
    revision: i64,
    expires_at: DateTime<Utc>,
    expired: bool,
    sealed: Option<Vec<u8>>,
}

pub(super) struct Attempt {
    pub id: Uuid,
    pub expires_at: DateTime<Utc>,
    revision: i64,
    payload: Payload,
}

impl Attempt {
    pub(super) fn phase(&self) -> &Phase {
        &self.payload.phase
    }

    pub(super) fn matches(&self, current: &Current<'_>) -> bool {
        let binding = &self.payload.binding;
        self.matches_owner(current) && binding.session == current.session.as_bytes()
    }

    pub(super) fn matches_owner(&self, current: &Current<'_>) -> bool {
        let binding = &self.payload.binding;
        binding.owner == current.owner
            && binding.provider == current.provider
            && binding.tenor == current.tenor
            && binding.endpoint == current.endpoint
    }
}

// Keep database details and plaintext out of public errors and diagnostics.
#[derive(Clone, Copy, Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("creation attempt not found")]
    NotFound,
    #[error("creation draft has expired or was abandoned")]
    Expired,
    #[error("creation attempt changed")]
    Conflict,
    #[error("creation journal unavailable")]
    Store,
}

pub(super) struct Store<'a> {
    pub pool: &'a PgPool,
    pub seal: &'a SessionStore,
}

impl Store<'_> {
    pub(super) async fn prepare(&self, id: Uuid, current: &Current<'_>) -> Result<Attempt, Error> {
        let payload = Payload {
            binding: Binding {
                owner: current.owner.into(),
                session: current.session.as_bytes().into(),
                provider: current.provider.into(),
                tenor: current.tenor.into(),
                endpoint: current.endpoint.into(),
            },
            phase: Phase::Preparing,
        };
        let sealed = self.seal.seal_members_world(id, &payload).map_err(|_| Error::Store)?;
        sqlx::query(
            "INSERT INTO service.members_world_attempts (id, owner, session_id, phase, expires_at, sealed) \
             VALUES ($1, $2, $3, 'preparing', clock_timestamp() + interval '24 hours', $4) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(current.owner)
        .bind(current.session.as_bytes())
        .bind(sealed)
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        let attempt = self.load(id, current.owner, current.session).await?;
        if !attempt.matches(current) {
            return Err(Error::NotFound);
        }
        Ok(attempt)
    }

    pub(super) async fn load(&self, id: Uuid, owner: &str, session: SessionRef) -> Result<Attempt, Error> {
        let row: Row = sqlx::query_as(
            "SELECT id, owner, session_id, phase, revision, expires_at, expires_at <= clock_timestamp() AS expired, sealed \
             FROM service.members_world_attempts WHERE id = $1 AND owner = $2 AND session_id = $3",
        )
        .bind(id).bind(owner).bind(session.as_bytes())
        .fetch_optional(self.pool).await.map_err(|_| Error::Store)?.ok_or(Error::NotFound)?;
        self.open(row)
    }

    // A replacement session may inspect this one exact phase. It cannot
    // inherit the original attempt's right to stage, finish, or cancel.
    pub(super) async fn load_for_recovery(&self, id: Uuid, current: &Current<'_>) -> Result<Attempt, Error> {
        let row: Row = sqlx::query_as(
            "SELECT id, owner, session_id, phase, revision, expires_at, false AS expired, sealed \
             FROM service.members_world_attempts \
             WHERE id = $1 AND owner = $2 AND session_id <> $3 AND phase = 'finishing'",
        )
        .bind(id)
        .bind(current.owner)
        .bind(current.session.as_bytes())
        .fetch_optional(self.pool)
        .await
        .map_err(|_| Error::Store)?
        .ok_or(Error::NotFound)?;
        let attempt = self.open(row)?;
        if !attempt.matches_owner(current) {
            return Err(Error::NotFound);
        }
        Ok(attempt)
    }

    pub(super) async fn created(&self, owner: &str, world: &str) -> Result<Attempt, Error> {
        let lookup = world_lookup(world);
        let row: Row = sqlx::query_as(
            "SELECT id, owner, session_id, phase, revision, expires_at, false AS expired, sealed \
             FROM service.members_world_attempts WHERE owner = $1 AND created_lookup = $2 AND phase = 'created'",
        )
        .bind(owner)
        .bind(lookup.as_slice())
        .fetch_optional(self.pool)
        .await
        .map_err(|_| Error::Store)?
        .ok_or(Error::NotFound)?;
        let attempt = self.open(row)?;
        if !matches!(attempt.phase(), Phase::Created { created } if created.world == world) {
            return Err(Error::Store);
        }
        Ok(attempt)
    }

    fn open(&self, row: Row) -> Result<Attempt, Error> {
        if row.phase == "abandoned" || (row.expired && !matches!(row.phase.as_str(), "finishing" | "created")) {
            return Err(Error::Expired);
        }
        let payload: Payload = self
            .seal
            .open_members_world(row.id, row.sealed.ok_or(Error::Store)?)
            .map_err(|_| Error::Store)?;
        if payload.binding.owner != row.owner
            || payload.binding.session != row.session_id
            || payload.phase.name() != row.phase
        {
            return Err(Error::Store);
        }
        Ok(Attempt {
            id: row.id,
            expires_at: row.expires_at,
            revision: row.revision,
            payload,
        })
    }

    /// Commit only the next phase; no caller holds a transaction during I/O.
    pub(super) async fn advance(&self, mut attempt: Attempt, next: Phase) -> Result<Attempt, Error> {
        if !attempt.phase().accepts(&next) {
            return Err(Error::Conflict);
        }
        let expires_at = match &next {
            Phase::Reserved { reservation } => DateTime::from_timestamp(reservation.receipt.expires_at, 0)
                .ok_or(Error::Store)?
                .min(attempt.expires_at),
            _ => attempt.expires_at,
        };
        let lookup = match &next {
            Phase::Created { created } => Some(world_lookup(&created.world)),
            _ => None,
        };
        attempt.payload.phase = next;
        let sealed = self
            .seal
            .seal_members_world(attempt.id, &attempt.payload)
            .map_err(|_| Error::Store)?;
        // Observe expiry after taking the row lock, not before a competing
        // cancellation or writer transaction releases it.
        let revision: Option<i64> = sqlx::query_scalar(
            "WITH locked AS MATERIALIZED ( \
               SELECT id, phase, expires_at FROM service.members_world_attempts \
               WHERE id = $1 AND revision = $2 FOR UPDATE \
             ) UPDATE service.members_world_attempts AS attempt \
               SET phase = $3, sealed = $4, expires_at = $5, created_lookup = $6, revision = attempt.revision + 1 \
               FROM locked WHERE attempt.id = locked.id AND (locked.phase = 'finishing' OR \
                 (locked.expires_at > clock_timestamp() AND $5 > clock_timestamp())) RETURNING attempt.revision",
        )
        .bind(attempt.id)
        .bind(attempt.revision)
        .bind(attempt.phase().name())
        .bind(sealed)
        .bind(expires_at)
        .bind(lookup.as_ref().map(<[u8; 32]>::as_slice))
        .fetch_optional(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        attempt.revision = revision.ok_or(Error::Conflict)?;
        attempt.expires_at = expires_at;
        Ok(attempt)
    }

    pub(super) async fn cancel(&self, attempt: &Attempt) -> Result<(), Error> {
        let updated = sqlx::query(
            "UPDATE service.members_world_attempts SET phase = 'abandoned', sealed = NULL, revision = revision + 1 \
             WHERE id = $1 AND revision = $2 AND phase IN ('preparing', 'reserving', 'reserved', 'staged')",
        )
        .bind(attempt.id)
        .bind(attempt.revision)
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        if updated.rows_affected() != 1 {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Once finish may have reached the tenor, expiry is not evidence that no
    /// World exists. Reap only drafts that could never have submitted genesis.
    pub(super) async fn reap_drafts(&self) -> Result<(), Error> {
        sqlx::query(
            "UPDATE service.members_world_attempts SET phase = 'abandoned', sealed = NULL, revision = revision + 1 \
             WHERE id IN (SELECT id FROM service.members_world_attempts \
               WHERE phase IN ('preparing', 'reserving', 'reserved', 'staged') AND expires_at <= clock_timestamp() \
               ORDER BY expires_at, id LIMIT 64 FOR UPDATE SKIP LOCKED)",
        )
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        // Keep a disarmed ID past even a tenor reservation taken immediately
        // before local expiry. An old browser cannot reuse it during that hold.
        sqlx::query(
            "DELETE FROM service.members_world_attempts WHERE id IN ( \
               SELECT id FROM service.members_world_attempts \
               WHERE phase = 'abandoned' AND expires_at <= clock_timestamp() - interval '48 hours' \
               ORDER BY expires_at, id LIMIT 64 FOR UPDATE SKIP LOCKED)",
        )
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        Ok(())
    }
}

fn world_lookup(did: &str) -> [u8; 32] {
    Sha256::digest(did.as_bytes()).into()
}
