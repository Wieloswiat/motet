//! Read-only recovery of a previously signed, independently authorized reservation.

use atproto_identity::plc::{self, Operation, PlcState};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Request};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_tenor_getmembersworldcreationreceipt::NSID;
use motet_rules::Did;
use motet_xrpc::{Access, Kind, Method};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::authorization::ServiceToken;
use crate::shard::{Op, Txn};
use crate::store::keys;
use crate::world::WorldInfo;

use super::{IdentityError, Reservation, SceneRead, load, verify_reserved};

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 4096,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Input {
    reservation: String,
    did: String,
    signed_fingerprint: String,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Found {
    Submitted,
    #[serde(rename_all = "camelCase")]
    Created {
        did: Did,
        handle: String,
        scene_read: SceneRead,
    },
}

pub(crate) struct Lookup {
    pub token: ServiceToken,
    pub input: Input,
}

impl Op for Lookup {
    type Output = Option<Found>;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let Input {
            reservation,
            did,
            signed_fingerprint,
        } = self.input;
        let mut expected = [0; 32];
        if !URL_SAFE_NO_PAD
            .decode_slice(signed_fingerprint, &mut expected)
            .is_ok_and(|len| len == expected.len())
            || !super::valid_reservation_id(&reservation)
            || plc::Did::parse(&did).is_err()
        {
            return Ok(None);
        }
        let reserved = match load(txn, &reservation).await {
            Ok(reserved) => reserved,
            Err(IdentityError::ReservationNotFound) => return Ok(None),
            Err(IdentityError::Json(_)) => {
                tracing::warn!("World receipt lookup found an unreadable reservation");
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if reserved.scene_read != SceneRead::MembersOnly || reserved.owner != self.token.issuer {
            return Ok(None);
        }
        let Some(signed) = reserved.signed.as_ref() else {
            if reserved.created {
                tracing::error!("completed World receipt has no stored signed genesis");
            }
            return Ok(None);
        };
        let bytes = atproto_dasl::to_vec(signed).map_err(|_| IdentityError::Inconsistent)?;
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        if actual != expected || plc::Did::from_genesis(signed)?.as_str() != did {
            return Ok(None);
        }
        self.token.check_fresh(txn).await?;
        verify_reserved(&reserved.operation, signed)?;
        let found = if reserved.created {
            let did = Did::new(did);
            verify_created(txn, &did, &reserved, signed).await?;
            Found::Created {
                did,
                handle: reserved.handle,
                scene_read: reserved.scene_read,
            }
        } else {
            Found::Submitted
        };
        Ok(Some(found))
    }
}

async fn verify_created(
    txn: &Txn<'_>,
    did: &Did,
    reserved: &Reservation,
    signed: &Operation,
) -> Result<(), IdentityError> {
    let mut genesis = PlcState::new();
    signed.apply_to(&mut genesis);
    let raw = txn
        .get(&keys::world_info(did))
        .await?
        .ok_or(IdentityError::Inconsistent)?;
    let world: WorldInfo = serde_json::from_slice(&raw)?;
    // The creation receipt records the original handle and owner, not current control.
    if world.did != *did || !genesis.to_document(did.as_str()).confirms_handle(&reserved.handle) {
        return Err(IdentityError::Inconsistent);
    }
    Ok(())
}

/// Mark registry and limit rejections private as well as handler responses.
pub(crate) async fn no_store(path: Result<Path<String>, PathRejection>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    if path.is_ok_and(|Path(nsid)| nsid == NSID) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    response
}
