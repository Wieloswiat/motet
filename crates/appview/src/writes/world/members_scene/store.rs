//! Retain only the request needed to replay the tenor's operation receipt.

use chrono::{DateTime, Utc};
use motet_lexicons::at_motet_pilot_worlddefs::MemberSelection;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::store::{SessionRef, SessionStore};

const MAX_CIPHERTEXT: usize = 8192;
// 100 selections add 5,021 bytes to the sealed JSON.
const MAX_WITH_CHARACTERS: usize = 14 * 1024;
const MAX_STAGED: i64 = 8;
const MAX_LIVE: i64 = 128;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Draft {
    pub world: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_label: Option<String>,
    pub cast: Vec<String>,
    #[serde(
        default,
        deserialize_with = "super::super::turn_days",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn_days: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_characters: Vec<MemberSelection>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Intent {
    pub draft: Draft,
    actor: String,
    session: Vec<u8>,
    provider: String,
    pub endpoint: String,
}

pub(super) struct Binding<'a> {
    pub actor: &'a str,
    pub session: SessionRef,
    pub provider: &'a str,
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("private scene attempt is missing or expired")]
    Unavailable,
    #[error("too many live scene attempts for this session")]
    Quota,
    #[error("private scene intent is too large")]
    Size,
    #[error("private scene journal is unavailable")]
    Store,
}

pub(super) struct Journal<'a> {
    pub pool: &'a PgPool,
    pub seal: &'a SessionStore,
}

impl Journal<'_> {
    pub(super) async fn stage(&self, binding: &Binding<'_>, draft: Draft, endpoint: String) -> Result<Uuid, Error> {
        let id = Uuid::now_v7();
        let intent = Intent {
            draft,
            actor: binding.actor.into(),
            session: binding.session.as_bytes().into(),
            provider: binding.provider.into(),
            endpoint,
        };
        let sealed = self
            .seal
            .seal_members_scene_open(id, &intent)
            .map_err(|_| Error::Store)?;
        let limit = if intent.draft.member_characters.is_empty() {
            MAX_CIPHERTEXT
        } else {
            MAX_WITH_CHARACTERS
        };
        if sealed.len() > limit {
            return Err(Error::Size);
        }
        self.reap().await?;
        let mut tx = self.pool.begin().await.map_err(|_| Error::Store)?;
        // Serialize quota checks across replicas for this cookie. Never hold
        // the session or attempt row lock during a call to the PDS or tenor.
        let session_expiry: DateTime<Utc> = sqlx::query_scalar(
            "SELECT expires_at FROM service.oauth_sessions WHERE id = $1 AND NOT revoked FOR UPDATE",
        )
        .bind(binding.session.as_bytes())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| Error::Store)?
        .ok_or(Error::Unavailable)?;
        let (staged, live): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE NOT attempted), count(*) FROM service.members_scene_open_attempts \
             WHERE session_id = $1 AND expires_at > clock_timestamp()",
        )
        .bind(binding.session.as_bytes())
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| Error::Store)?;
        if staged >= MAX_STAGED || live >= MAX_LIVE {
            return Err(Error::Quota);
        }
        let written = sqlx::query(
            "INSERT INTO service.members_scene_open_attempts (id, session_id, expires_at, session_expires_at, sealed) \
             SELECT $1, $2, least($3, clock_timestamp() + interval '30 minutes'), $3, $4 WHERE $3 > clock_timestamp()",
        )
        .bind(id)
        .bind(binding.session.as_bytes())
        .bind(session_expiry)
        .bind(sealed)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Store)?;
        if written.rows_affected() != 1 {
            return Err(Error::Unavailable);
        }
        tx.commit().await.map_err(|_| Error::Store)?;
        Ok(id)
    }

    pub(super) async fn load(&self, binding: &Binding<'_>, id: Uuid) -> Result<Intent, Error> {
        let sealed: Vec<u8> = sqlx::query_scalar(
            "SELECT sealed FROM service.members_scene_open_attempts \
             WHERE id = $1 AND session_id = $2 AND expires_at > clock_timestamp()",
        )
        .bind(id)
        .bind(binding.session.as_bytes())
        .fetch_optional(self.pool)
        .await
        .map_err(|_| Error::Store)?
        .ok_or(Error::Unavailable)?;
        let intent: Intent = self
            .seal
            .open_members_scene_open(id, sealed)
            .map_err(|_| Error::Store)?;
        if intent.actor != binding.actor
            || intent.session != binding.session.as_bytes()
            || intent.provider != binding.provider
        {
            return Err(Error::Unavailable);
        }
        Ok(intent)
    }

    /// Expiry is checked after locking so a blocked request cannot start an
    /// expired draft. Once it can send, keep the exact request until the
    /// original session deadline, even if a response was already received.
    pub(super) async fn begin_dispatch(&self, session: SessionRef, id: Uuid) -> Result<(), Error> {
        let written = sqlx::query(
            "WITH locked AS MATERIALIZED ( \
               SELECT id, expires_at, session_expires_at FROM service.members_scene_open_attempts \
               WHERE id = $1 AND session_id = $2 FOR UPDATE \
             ) UPDATE service.members_scene_open_attempts AS attempt \
               SET attempted = true, expires_at = locked.session_expires_at FROM locked \
               WHERE attempt.id = locked.id AND locked.expires_at > clock_timestamp()",
        )
        .bind(id)
        .bind(session.as_bytes())
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        if written.rows_affected() != 1 {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    async fn reap(&self) -> Result<(), Error> {
        sqlx::query(
            "DELETE FROM service.members_scene_open_attempts WHERE id IN ( \
                SELECT id FROM service.members_scene_open_attempts WHERE expires_at <= clock_timestamp() \
                ORDER BY expires_at, id LIMIT 64 FOR UPDATE SKIP LOCKED)",
        )
        .execute(self.pool)
        .await
        .map_err(|_| Error::Store)?;
        Ok(())
    }
}
