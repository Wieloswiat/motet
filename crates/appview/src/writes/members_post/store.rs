//! Accepted attempts survive rebuild and cannot change destination or record.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

use crate::auth::store::SessionStore;

use super::{Binding, Pin, Progress};

const MAX_ATTEMPTS: i64 = 128;
const MAX_SEALED: usize = 8192;

#[derive(Serialize, Deserialize)]
struct BoundPin {
    author: String,
    provider: String,
    pin: Pin,
}

pub(super) struct Attempt {
    pub pin: Pin,
    pub progress: Progress,
}

pub(super) struct Claim {
    pub attempt: Attempt,
    owner: Uuid,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("attempt unavailable for this session")]
    Missing,
    #[error("another request holds this attempt")]
    Busy,
    #[error("session reached its private post attempt limit")]
    Quota,
    #[error("the reply contradicts the saved admission")]
    Contradiction,
    #[error("private post journal unavailable")]
    Unavailable,
}

type Row = (Vec<u8>, Json<Progress>);

pub(super) struct Journal<'a> {
    pub pool: &'a PgPool,
    pub seal: &'a SessionStore,
}

impl Journal<'_> {
    /// A replay receives the existing pin, even if the caller supplied a newly
    /// allocated candidate. Do not recover or send until its content matches.
    pub(super) async fn accept(&self, binding: &Binding<'_>, id: Uuid, pin: Pin) -> Result<Attempt, Error> {
        let session = binding.session.as_bytes();
        self.reap().await?;
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        // Serialize bounded allocation per original cookie, not across authors.
        let expiry: DateTime<Utc> = sqlx::query_scalar(
            "SELECT expires_at FROM service.oauth_sessions WHERE id = $1 AND NOT revoked FOR UPDATE",
        )
        .bind(session)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?
        .ok_or(Error::Missing)?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT sealed, outcome FROM service.members_post_attempts \
             WHERE session_id = $1 AND id = $2 AND expires_at > clock_timestamp()",
        )
        .bind(session)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?;
        if let Some(row) = row {
            return self.open(binding, id, row);
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM service.members_post_attempts WHERE session_id = $1")
            .bind(session)
            .fetch_one(&mut *tx)
            .await
            .map_err(unavailable)?;
        if count >= MAX_ATTEMPTS {
            return Err(Error::Quota);
        }
        let bound = BoundPin {
            author: binding.author.into(),
            provider: binding.provider.into(),
            pin,
        };
        let sealed = self
            .seal
            .seal_members_post(binding.session, id, &bound)
            .map_err(unavailable)?;
        if sealed.len() > MAX_SEALED {
            return Err(Error::Unavailable);
        }
        let progress = Progress::Prepared;
        let written = sqlx::query(
            "INSERT INTO service.members_post_attempts (session_id, id, expires_at, sealed, outcome) \
             SELECT $1, $2, $3, $4, $5 WHERE $3 > clock_timestamp()",
        )
        .bind(session)
        .bind(id)
        .bind(expiry)
        .bind(sealed)
        .bind(Json(&progress))
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        if written.rows_affected() != 1 {
            return Err(Error::Missing);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(Attempt {
            pin: bound.pin,
            progress,
        })
    }

    pub(super) async fn load(&self, binding: &Binding<'_>, id: Uuid) -> Result<Option<Attempt>, Error> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT sealed, outcome FROM service.members_post_attempts \
             WHERE session_id = $1 AND id = $2 AND expires_at > clock_timestamp()",
        )
        .bind(binding.session.as_bytes())
        .bind(id)
        .fetch_optional(self.pool)
        .await
        .map_err(unavailable)?;
        row.map(|row| self.open(binding, id, row)).transpose()
    }

    pub(super) async fn claim(&self, binding: &Binding<'_>, id: Uuid) -> Result<Claim, Error> {
        let owner = Uuid::now_v7();
        // Check the deadline after locking, not before waiting for a writer.
        let row: Row = sqlx::query_as(
            "WITH locked AS MATERIALIZED (SELECT session_id, id, expires_at, claim_until \
               FROM service.members_post_attempts WHERE session_id = $1 AND id = $2 FOR UPDATE) \
             UPDATE service.members_post_attempts AS attempt \
             SET claim = $3, claim_until = clock_timestamp() + interval '90 seconds' FROM locked \
             WHERE (attempt.session_id, attempt.id) = (locked.session_id, locked.id) \
               AND locked.expires_at > clock_timestamp() \
               AND (locked.claim_until IS NULL OR locked.claim_until <= clock_timestamp()) \
             RETURNING attempt.sealed, attempt.outcome",
        )
        .bind(binding.session.as_bytes())
        .bind(id)
        .bind(owner)
        .fetch_optional(self.pool)
        .await
        .map_err(unavailable)?
        .ok_or(Error::Busy)?;
        Ok(Claim {
            attempt: self.open(binding, id, row)?,
            owner,
        })
    }

    pub(super) async fn advance(
        &self,
        binding: &Binding<'_>,
        id: Uuid,
        claim: &Claim,
        progress: Progress,
    ) -> Result<Progress, Error> {
        let mut tx = self.pool.begin().await.map_err(unavailable)?;
        let saved: Option<Json<Progress>> = sqlx::query_scalar(
            "WITH locked AS MATERIALIZED (SELECT outcome, expires_at, claim_until, claim \
               FROM service.members_post_attempts WHERE session_id = $1 AND id = $2 FOR UPDATE) \
             SELECT outcome FROM locked WHERE expires_at > clock_timestamp() \
               AND claim_until > clock_timestamp() AND claim = $3",
        )
        .bind(binding.session.as_bytes())
        .bind(id)
        .bind(claim.owner)
        .fetch_optional(&mut *tx)
        .await
        .map_err(unavailable)?;
        let Json(saved) = saved.ok_or(Error::Busy)?;
        let progress = preserve_admission(&saved, progress)?;
        let changed = sqlx::query(
            "UPDATE service.members_post_attempts SET outcome = $4 \
             WHERE session_id = $1 AND id = $2 AND claim = $3 \
             AND expires_at > clock_timestamp() AND claim_until > clock_timestamp()",
        )
        .bind(binding.session.as_bytes())
        .bind(id)
        .bind(claim.owner)
        .bind(Json(&progress))
        .execute(&mut *tx)
        .await
        .map_err(unavailable)?;
        if changed.rows_affected() == 0 {
            return Err(Error::Busy);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(progress)
    }

    pub(super) async fn release(&self, binding: &Binding<'_>, id: Uuid, claim: Claim) -> Result<(), Error> {
        sqlx::query(
            "UPDATE service.members_post_attempts SET claim = NULL, claim_until = NULL \
             WHERE session_id = $1 AND id = $2 AND claim = $3",
        )
        .bind(binding.session.as_bytes())
        .bind(id)
        .bind(claim.owner)
        .execute(self.pool)
        .await
        .map_err(unavailable)?;
        Ok(())
    }

    fn open(&self, binding: &Binding<'_>, id: Uuid, (sealed, Json(progress)): Row) -> Result<Attempt, Error> {
        let bound: BoundPin = self
            .seal
            .open_members_post(binding.session, id, sealed)
            .map_err(unavailable)?;
        if bound.author != binding.author || bound.provider != binding.provider {
            return Err(Error::Missing);
        }
        Ok(Attempt {
            pin: bound.pin,
            progress,
        })
    }

    async fn reap(&self) -> Result<(), Error> {
        sqlx::query(
            "DELETE FROM service.members_post_attempts WHERE (session_id, id) IN ( \
                SELECT session_id, id FROM service.members_post_attempts WHERE expires_at <= clock_timestamp() \
                ORDER BY expires_at, session_id, id LIMIT 64 FOR UPDATE SKIP LOCKED)",
        )
        .execute(self.pool)
        .await
        .map_err(unavailable)?;
        Ok(())
    }
}

fn preserve_admission(saved: &Progress, next: Progress) -> Result<Progress, Error> {
    let Progress::Admitted { epoch, seq, published } = *saved else {
        return Ok(next);
    };
    match next {
        Progress::Admitted {
            epoch: received_epoch,
            seq: received_seq,
            published: affirmed,
        } if epoch == received_epoch && seq == received_seq => Ok(Progress::Admitted {
            epoch,
            seq,
            published: published || affirmed,
        }),
        _ => Err(Error::Contradiction),
    }
}

fn unavailable(_: impl std::error::Error) -> Error {
    Error::Unavailable
}
