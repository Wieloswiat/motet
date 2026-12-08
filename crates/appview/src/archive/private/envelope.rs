//! Private object encryption. Object names and the ordinary log carry no scope.

use bytes::{BufMut as _, Bytes, BytesMut};
use chacha20poly1305::aead::{Aead as _, AeadInPlace as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use super::PrivateArchiveError;

const VERSION: u8 = 1;
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const OVERHEAD: usize = 1 + NONCE_BYTES + TAG_BYTES;

pub(super) struct Sealer(XChaCha20Poly1305);

impl Sealer {
    pub(super) fn new(master: Zeroizing<[u8; KEY_BYTES]>) -> Self {
        let cipher = XChaCha20Poly1305::new((&*master).into());
        drop(master);
        Self(cipher)
    }

    /// The associated data identifies this wrapped key even when replay has
    /// not yet learned its scope. The scope itself is inside the sealed key.
    pub(super) fn wrap(
        &self,
        key: &DataKey,
        context: &[u8],
        scope: &impl Serialize,
    ) -> Result<Bytes, PrivateArchiveError> {
        let meta = Zeroizing::new(serde_json::to_vec(scope).map_err(|_| PrivateArchiveError::Envelope)?);
        let mut wrapped = Zeroizing::new(Vec::with_capacity(KEY_BYTES + meta.len()));
        wrapped.extend_from_slice(key.0.as_ref());
        wrapped.extend_from_slice(&meta);
        seal(&self.0, context, &wrapped)
    }

    pub(super) fn unwrap<S: DeserializeOwned>(
        &self,
        context: &[u8],
        wrapped_key: &[u8],
    ) -> Result<(DataKey, S), PrivateArchiveError> {
        let plain = Zeroizing::new(open(&self.0, context, wrapped_key)?);
        let (key, meta) = plain.split_at_checked(KEY_BYTES).ok_or(PrivateArchiveError::Envelope)?;
        let mut material = Zeroizing::new([0; KEY_BYTES]);
        material.copy_from_slice(key);
        let scope = serde_json::from_slice(meta).map_err(|_| PrivateArchiveError::Envelope)?;
        Ok((DataKey(material), scope))
    }
}

pub(super) struct DataKey(Zeroizing<[u8; KEY_BYTES]>);

impl DataKey {
    pub(super) fn generate() -> Result<Self, PrivateArchiveError> {
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        getrandom::fill(key.as_mut()).map_err(|_| PrivateArchiveError::Random)?;
        Ok(Self(key))
    }

    pub(super) fn seal(&self, context: &[u8], bytes: &[u8]) -> Result<Bytes, PrivateArchiveError> {
        seal(&XChaCha20Poly1305::new((&*self.0).into()), context, bytes)
    }

    pub(super) fn open(&self, context: &[u8], bytes: &[u8]) -> Result<Vec<u8>, PrivateArchiveError> {
        open(&XChaCha20Poly1305::new((&*self.0).into()), context, bytes)
    }
}

fn seal(cipher: &XChaCha20Poly1305, context: &[u8], bytes: &[u8]) -> Result<Bytes, PrivateArchiveError> {
    let mut nonce = [0; NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| PrivateArchiveError::Random)?;
    let mut out = BytesMut::with_capacity(OVERHEAD + bytes.len());
    out.put_u8(VERSION);
    out.extend_from_slice(&nonce);
    let offset = out.len();
    out.extend_from_slice(bytes);
    let body = out.get_mut(offset..).ok_or(PrivateArchiveError::Envelope)?;
    let tag = cipher
        .encrypt_in_place_detached((&nonce).into(), context, body)
        .map_err(|_| PrivateArchiveError::Envelope)?;
    out.extend_from_slice(&tag);
    Ok(out.freeze())
}

fn open(cipher: &XChaCha20Poly1305, context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, PrivateArchiveError> {
    let (version, sealed) = sealed.split_first().ok_or(PrivateArchiveError::Envelope)?;
    if *version != VERSION {
        return Err(PrivateArchiveError::Envelope);
    }
    let (nonce, msg) = sealed
        .split_at_checked(NONCE_BYTES)
        .ok_or(PrivateArchiveError::Envelope)?;
    let nonce = <[u8; NONCE_BYTES]>::try_from(nonce).map_err(|_| PrivateArchiveError::Envelope)?;
    cipher
        .decrypt(&XNonce::from(nonce), Payload { msg, aad: context })
        .map_err(|_| PrivateArchiveError::Envelope)
}
