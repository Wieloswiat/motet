//! Reserve both the operation and the service token without spending either.
//!
//! The issued credential owns the reservations. An expired reservation can be
//! replaced, and its old owner cannot release the replacement during cleanup.

use motet_rules::OperationId;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{SpaceError, Txn, decode, encode, keys, now_secs};
use crate::authorization::Actor;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct AdmissionFence {
    op: [u8; 32],
    token: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Slot {
    jti: String,
    until: u64,
}

impl AdmissionFence {
    pub(crate) fn for_request(actor: &Actor, operation: &OperationId) -> Result<Self, SpaceError> {
        Ok(Self {
            op: Sha256::digest(serde_json::to_vec(&(&actor.world, &actor.member, operation))?).into(),
            // Mirror the spent-token key: an issuer's JTI cannot race itself
            // even if distinct service tokens reuse it across Worlds.
            token: Sha256::digest(serde_json::to_vec(&(&actor.member, actor.token_id()?))?).into(),
        })
    }

    fn keys(&self) -> [Vec<u8>; 2] {
        [
            keys::admission_op_slot(&self.op),
            keys::admission_token_slot(&self.token),
        ]
    }

    pub(crate) async fn is_busy(&self, txn: &Txn<'_>) -> Result<bool, SpaceError> {
        let now = now_secs();
        for key in self.keys() {
            if read_slot(txn, &key).await?.is_some_and(|slot| slot.until > now) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn claim(&self, txn: &mut Txn<'_>, jti: &str, until: u64) -> Result<(), SpaceError> {
        let value = encode(&Slot { jti: jti.into(), until })?;
        for key in self.keys() {
            txn.put(key, value.clone());
        }
        Ok(())
    }

    pub(super) async fn owns(&self, txn: &Txn<'_>, jti: &str) -> Result<bool, SpaceError> {
        for key in self.keys() {
            if read_slot(txn, &key).await?.is_none_or(|slot| slot.jti != jti) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) async fn release(&self, txn: &mut Txn<'_>, jti: &str) -> Result<(), SpaceError> {
        for key in self.keys() {
            if read_slot(txn, &key).await?.is_some_and(|slot| slot.jti == jti) {
                txn.delete(key);
            }
        }
        Ok(())
    }
}

async fn read_slot(txn: &Txn<'_>, key: &[u8]) -> Result<Option<Slot>, SpaceError> {
    txn.get(key).await?.map(|raw| decode(&raw)).transpose()
}
