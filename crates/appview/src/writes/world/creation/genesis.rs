//! Validate the trusted-host reservation again before binding private consent.

use atproto_identity::key::{KeyData, KeyType, identify_key};
use atproto_identity::plc::{self, Operation, UnsignedOperation};
use atproto_identity::validation::is_valid_handle;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use motet_lexicons::at_motet_pilot_tenor_reservemembersworld::ReserveMembersWorldOutput;
use serde::Deserialize as _;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use url::Url;

use super::store::{Draft, Reserved, Signed};

#[derive(Debug, thiserror::Error)]
#[error("the signed World genesis does not match the reservation")]
pub(super) struct Invalid;

fn owner_key(value: &str) -> Result<KeyData, Invalid> {
    let key = identify_key(value).map_err(|_| Invalid)?;
    if !value.starts_with("did:key:") || !matches!(key.key_type(), KeyType::P256Public | KeyType::K256Public) {
        return Err(Invalid);
    }
    Ok(key)
}

pub(super) fn draft(mut draft: Draft) -> Result<Draft, Invalid> {
    if draft.handle.starts_with('@') || draft.handle.contains('/') || draft.name.len() > 640 {
        return Err(Invalid);
    }
    draft.handle = is_valid_handle(&draft.handle).ok_or(Invalid)?;
    owner_key(&draft.rotation_key)?;
    Ok(draft)
}

pub(super) fn validate_reservation(
    draft: Draft,
    receipt: ReserveMembersWorldOutput,
    endpoint: &str,
) -> Result<Reserved, Invalid> {
    let id = URL_SAFE_NO_PAD.decode(&receipt.reservation).map_err(|_| Invalid)?;
    if id.len() != 32 || URL_SAFE_NO_PAD.encode(id) != receipt.reservation {
        return Err(Invalid);
    }
    let unsigned = UnsignedOperation::deserialize(&receipt.operation).map_err(|_| Invalid)?;
    let UnsignedOperation::PlcOperation {
        rotation_keys,
        verification_methods,
        also_known_as,
        services,
        prev,
    } = &unsigned
    else {
        return Err(Invalid);
    };
    let expected_endpoint = Url::parse(endpoint).map_err(|_| Invalid)?;
    if prev.is_some()
        || rotation_keys.as_slice() != [draft.rotation_key.as_str()]
        || also_known_as.as_slice() != [format!("at://{}", draft.handle)]
        || verification_methods.len() != 2
        || verification_methods
            .get("atproto")
            .is_none_or(|key| owner_key(key).is_err())
        || verification_methods
            .get("atproto_kem")
            .is_none_or(|key| owner_key(key).is_err())
        || services.len() != 2
    {
        return Err(Invalid);
    }
    for (name, kind) in [
        ("atproto_pds", "AtprotoPersonalDataServer"),
        ("motet_tenor", "MotetTenor"),
    ] {
        let service = services.get(name).ok_or(Invalid)?;
        if service.service_type != kind || Url::parse(&service.endpoint).ok().as_ref() != Some(&expected_endpoint) {
            return Err(Invalid);
        }
    }
    let canonical = atproto_dasl::to_vec(&unsigned).map_err(|_| Invalid)?;
    let supplied = atproto_dasl::to_vec_from_json(&receipt.operation).map_err(|_| Invalid)?;
    if canonical != supplied || URL_SAFE_NO_PAD.encode(canonical) != receipt.signing_bytes {
        return Err(Invalid);
    }
    Ok(Reserved { draft, receipt })
}

pub(super) fn signature_fingerprint(raw: &Value) -> Result<(Operation, [u8; 32]), Invalid> {
    let genesis = Operation::deserialize(raw).map_err(|_| Invalid)?;
    let bytes = atproto_dasl::to_vec(&genesis).map_err(|_| Invalid)?;
    if !genesis.is_genesis() || atproto_dasl::to_vec_from_json(raw).map_err(|_| Invalid)? != bytes {
        return Err(Invalid);
    }
    Ok((genesis, Sha256::digest(bytes).into()))
}

pub(super) fn validate_signature(reserved: &Reserved, mut raw: Value) -> Result<Signed, Invalid> {
    let (genesis, fingerprint) = signature_fingerprint(&raw)?;
    raw.as_object_mut().ok_or(Invalid)?.remove("sig").ok_or(Invalid)?;
    if raw != reserved.receipt.operation {
        return Err(Invalid);
    }
    genesis
        .verify(&[owner_key(&reserved.draft.rotation_key)?])
        .map_err(|_| Invalid)?;
    let world = plc::Did::from_genesis(&genesis).map_err(|_| Invalid)?.to_string();
    Ok(Signed {
        reservation: reserved.receipt.reservation.clone(),
        did: world,
        handle: reserved.draft.handle.clone(),
        genesis,
        fingerprint,
    })
}
