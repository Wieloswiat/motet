//! Release a World reply under the grant that dispatched it. The public
//! epoch can be locked for a long time even when conversion rolls back.
//! Never pin a login while waiting on it or hold either lock over HTTP.

use axum::http::HeaderMap;
use motet_xrpc::XrpcError;
use sqlx::{Postgres, Transaction};

use crate::api::{State, lock_public_reads};
use crate::auth::store::SessionRef;
use crate::writes::client::Target;

#[derive(Clone, Copy)]
pub(crate) enum Access<'a> {
    /// Existing public scenes stay readable until the host has drained.
    History(&'a str),
    /// Stop offering public table actions on the first attempt to close.
    Open(&'a str),
    /// A pending conversion might still need someone to leave or cancel.
    Cleanup(&'a str),
    /// Creation and deletion don't depend on a public view of the World.
    Host,
    /// The caller checks the selected Space and its separate consent.
    Members,
}

impl Access<'_> {
    async fn check(self, tx: &mut Transaction<'_, Postgres>) -> Result<(), XrpcError> {
        let world = match self {
            Self::History(world) | Self::Open(world) | Self::Cleanup(world) => world,
            Self::Host | Self::Members => return Ok(()),
        };
        let denied: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM service.public_post_cutoff WHERE world = $1 AND \
             (reads_restricted OR ($2 AND started IS NOT NULL) OR ($3 AND pending_start IS NOT NULL)))",
        )
        .bind(world)
        .bind(!matches!(self, Self::History(_)))
        .bind(matches!(self, Self::Open(_)))
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| XrpcError::Internal)?;
        if denied { Err(XrpcError::NotFound) } else { Ok(()) }
    }
}

pub(crate) struct Delegation<'a> {
    pub(crate) reference: SessionRef,
    pub(crate) actor: &'a str,
    pub(crate) browser: Option<&'a HeaderMap>,
}

impl Delegation<'_> {
    pub(crate) async fn check(
        &self,
        state: &State,
        target: &Target,
        method: &str,
        access: Access<'_>,
    ) -> Result<(), XrpcError> {
        let mut tx = state.pool.begin().await.map_err(|_| XrpcError::Internal)?;
        if !matches!(access, Access::Host | Access::Members) {
            lock_public_reads(&mut tx).await.map_err(|_| XrpcError::Internal)?;
        }
        // The per-World table can be busy too. Let sign-out finish first.
        access.check(&mut tx).await?;
        state
            .auth
            .lock_rpc(
                &mut tx,
                self.reference,
                self.actor,
                self.browser,
                target.audience(),
                method,
            )
            .await?;
        // The epoch lock prevents permanent restriction, but a pending or
        // confirmed start can still commit while the grant is locked elsewhere.
        if matches!(access, Access::Open(_) | Access::Cleanup(_)) {
            access.check(&mut tx).await?;
        }
        tx.commit().await.map_err(|_| XrpcError::Internal)
    }
}
