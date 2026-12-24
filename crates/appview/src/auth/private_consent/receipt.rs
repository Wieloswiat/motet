//! One-shot OAuth approval for reading a lost creation receipt.

use std::fmt;

use axum::http::HeaderMap;
use axum::response::Response;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ConsentError, CreationAudience, Intent, Server, SessionRef, Target, exact_grant, valid_reservation, world_did,
};

pub(super) const LOOKUP_RECEIPT: &str = "at.motet.pilot.tenor.getMembersWorldCreationReceipt";

/// Authority to request one read of the original creation receipt.
/// The trusted producer builds this from an authorized, persisted Finishing row.
#[derive(Debug)]
pub struct ReceiptLookup(pub(super) Intent);

impl ReceiptLookup {
    /// Bind consent to the new browser session and the exact signed attempt.
    #[must_use]
    pub fn from_finishing(
        owner: SessionRef,
        attempt: Uuid,
        owner_did: &str,
        host: &str,
        reservation: &str,
        world: &str,
        fingerprint: [u8; 32],
    ) -> Option<Self> {
        let host = CreationAudience::parse(host).ok()?;
        if !world_did(world) || !valid_reservation(reservation) {
            return None;
        }
        Some(Self(Intent {
            owner,
            attempt,
            target: Target::Receipt(ReceiptBinding {
                owner: owner_did.to_owned(),
                host: host.0,
                reservation: reservation.to_owned(),
                world: world.to_owned(),
                fingerprint,
            }),
        }))
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct ReceiptBinding {
    owner: String,
    host: String,
    reservation: String,
    world: String,
    fingerprint: [u8; 32],
}

impl ReceiptBinding {
    pub(super) fn matches_owner(&self, host: &CreationAudience, owner: &str) -> bool {
        self.host == host.0 && self.owner == owner
    }

    pub(super) fn proof_scope(&self, attempt: Uuid) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&(attempt, self))
    }
}

/// Exact bare-host receipt token, never proof that a World was created.
pub struct ReceiptToken(String);

impl fmt::Debug for ReceiptToken {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ReceiptToken").finish_non_exhaustive()
    }
}

impl ReceiptToken {
    /// Consume for an immediate receipt-only RPC on the bound host.
    #[must_use]
    pub fn into_bearer(self) -> String {
        self.0
    }
}

impl Server {
    /// Always request new consent, even for an already covered receipt scope.
    /// Callback approval does not perform the lookup or resume creation.
    pub async fn start_private_receipt_consent(
        &self,
        headers: &HeaderMap,
        lookup: ReceiptLookup,
    ) -> Result<Response, ConsentError> {
        self.start_private_consent(headers, lookup.0).await
    }

    /// Spend the receipt approval before asking the PDS for a read-only token.
    /// Every retry (including after a PDS or tenor error) needs fresh consent.
    pub async fn private_receipt_token(
        &self,
        headers: &HeaderMap,
        lookup: &ReceiptLookup,
    ) -> Result<Option<ReceiptToken>, ConsentError> {
        let intent = &lookup.0;
        let Target::Receipt(binding) = &intent.target else {
            return Ok(None);
        };
        let (config, current) = self.bound_owner_grant(headers, intent).await?;
        if !exact_grant(&current.grant.scope, &intent.target.scope(config, &current.grant.scope))
            || current.grant.expires_at <= Utc::now().timestamp()
        {
            return Ok(None);
        }
        let scope = binding
            .proof_scope(intent.attempt)
            .map_err(|_| ConsentError::Unavailable)?;
        if !self
            .store
            .consume_receipt_proof(&intent.owner, current.generation, &scope)
            .await
            .map_err(|_| ConsentError::Unavailable)?
        {
            return Ok(None);
        }
        let (_, live) = self.bound_owner_grant(headers, intent).await?;
        if live.generation != current.generation {
            return Ok(None);
        }
        self.mint_private_host_token(headers, intent, config, &current, LOOKUP_RECEIPT)
            .await
            .map(|token| token.map(ReceiptToken))
    }
}
