//! Custody of World keys and dice seeds: each secret is sealed under the
//! tenor's master key before storage, so the bucket alone never yields keys or
//! unrevealed roll seeds.
//!
//! The master key lives outside the bucket (a file the operator provides).
//! Losing it loses every World's signing keys and pending roll seeds, and
//! backing it up is part of backing up the tenor (the plan's "What a tenor
//! keeps"). Each sealed blob binds its World and purpose (or `RequestKey`) as
//! associated data, so copying a blob into another World or request fails to
//! open.
//!
//! [`KeyData`] prints its private key through `Display`. Nothing here formats
//! one, and no error carries secret material.

use std::fmt;
use std::path::Path;

use atproto_identity::key::{KeyData, KeyType, generate_key};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use motet_dice::SEED_LEN;
use motet_rules::Did;
use motet_rules::dice::{Audience, RequestKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const NONCE_LEN: usize = 24;
/// The sealed format this code writes. Opening a format it doesn't know is
/// an error, never a guess.
const SEALED_FORMAT: u8 = 1;
const DICE_SEED_DOMAIN: &[u8] = b"motet-dice-seed/1";
/// Trailing sentinel outside ASCII `Purpose` names so seed AAD never collides
/// with any World or reservation key AAD.
const DICE_SEED_SENTINEL: u8 = 0xff;

/// What a World key is for. Each World has at most one key per purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    /// The `#atproto` key: signs repo commits and service-auth tokens.
    Signing,
    /// The `#atproto_kem` key: Spaces' shared secrets.
    Kem,
    /// A rotation key the tenor holds, only when the owner opted in.
    Rotation,
}

impl Purpose {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Signing => "signing",
            Self::Kem => "kem",
            Self::Rotation => "rotation",
        }
    }

    /// The curve each purpose uses: K-256 for signing, as the reference PDSes
    /// do; P-256 for KEM, which Spaces requires, and for rotation.
    #[must_use]
    pub fn key_type(self) -> KeyType {
        match self {
            Self::Signing => KeyType::K256Private,
            Self::Kem | Self::Rotation => KeyType::P256Private,
        }
    }
}

#[derive(Debug, Error)]
pub enum KeyError {
    #[error("the master key file can't be read: {0}")]
    Read(#[source] std::io::Error),
    #[error("the master key must be 32 bytes, base64 or raw")]
    BadMasterKey,
    #[error("a sealed secret didn't open: wrong master key, World, purpose or request, or corrupt")]
    Unseal,
    #[error("a sealed secret has format {0}, which this tenor doesn't know")]
    UnknownFormat(u8),
    #[error("generating a key failed")]
    Generate,
    #[error("the OS random source failed")]
    Random,
}

/// The tenor's master key. Its `Debug` doesn't show the key.
pub struct MasterKey {
    cipher: XChaCha20Poly1305,
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(..)")
    }
}

impl MasterKey {
    #[must_use]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self {
            cipher: XChaCha20Poly1305::new(bytes.into()),
        }
    }

    /// Reads a master key file: 32 raw bytes, or their standard base64 with
    /// surrounding whitespace.
    pub fn from_file(path: &Path) -> Result<Self, KeyError> {
        use base64::Engine as _;
        let contents = std::fs::read(path).map_err(KeyError::Read)?;
        let bytes = if let Ok(raw) = <[u8; 32]>::try_from(contents.as_slice()) {
            raw
        } else {
            let text = std::str::from_utf8(&contents).map_err(|_| KeyError::BadMasterKey)?;
            base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .ok()
                .and_then(|decoded| <[u8; 32]>::try_from(decoded).ok())
                .ok_or(KeyError::BadMasterKey)?
        };
        Ok(Self::from_bytes(&bytes))
    }

    /// A fresh random master key, for tests and first-run setup.
    pub fn generate() -> Result<Self, KeyError> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| KeyError::Random)?;
        Ok(Self::from_bytes(&bytes))
    }

    /// Seals a private key for one World and purpose.
    pub fn seal(&self, world: &Did, purpose: Purpose, key: &KeyData) -> Result<Vec<u8>, KeyError> {
        self.seal_for(world.as_str(), purpose, key)
    }

    /// Seals a 32-byte dice seed bound to `world` and `request`.
    pub fn seal_dice_seed(
        &self,
        world: &Did,
        request: &RequestKey,
        seed: &[u8; SEED_LEN],
    ) -> Result<Vec<u8>, KeyError> {
        self.seal_secret(&dice_seed_associated_data(world, request), seed)
    }

    // A continuation can point at a World the player cannot see. Bind it to
    // the account, with a domain separate from reserved keys and dice seeds.
    pub(crate) fn seal_world_cursor(&self, actor: &Did, after: &Did) -> Result<Vec<u8>, KeyError> {
        self.seal_secret(world_cursor_domain(actor).as_bytes(), after.as_str().as_bytes())
    }

    pub(crate) fn open_world_cursor(&self, actor: &Did, cursor: &[u8]) -> Result<Did, KeyError> {
        let bytes = self.unseal_secret(world_cursor_domain(actor).as_bytes(), cursor)?;
        String::from_utf8(bytes).map(Did::new).map_err(|_| KeyError::Unseal)
    }

    pub(crate) fn seal_activity_cursor(&self, actor: &Did, position: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.seal_secret(activity_cursor_domain(actor).as_bytes(), position)
    }

    pub(crate) fn open_activity_cursor(&self, actor: &Did, cursor: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.unseal_secret(activity_cursor_domain(actor).as_bytes(), cursor)
    }

    // Bind each application and receipt to its exact World, account and row.
    pub(crate) fn seal_application(&self, key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.seal_secret(&application_domain(key), plaintext)
    }

    pub(crate) fn open_application(&self, key: &[u8], sealed: &[u8]) -> Result<Vec<u8>, KeyError> {
        self.unseal_secret(&application_domain(key), sealed)
    }

    pub(crate) fn seal_reserved(
        &self,
        reservation: &str,
        purpose: Purpose,
        key: &KeyData,
    ) -> Result<Vec<u8>, KeyError> {
        self.seal_for(&format!("reservation/{reservation}"), purpose, key)
    }

    fn seal_for(&self, subject: &str, purpose: Purpose, key: &KeyData) -> Result<Vec<u8>, KeyError> {
        self.seal_secret(&associated_data(subject, purpose), key.bytes())
    }

    fn seal_secret(&self, context: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, KeyError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| KeyError::Random)?;
        let sealed = self
            .cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: context,
                },
            )
            .map_err(|_| KeyError::Unseal)?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
        out.push(SEALED_FORMAT);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Opens a key [`MasterKey::seal`] sealed for the same World and purpose.
    pub fn unseal(&self, world: &Did, purpose: Purpose, sealed: &[u8]) -> Result<KeyData, KeyError> {
        self.unseal_for(world.as_str(), purpose, sealed)
    }

    /// Opens a 32-byte dice seed sealed for the exact same `world` and `request`.
    pub fn unseal_dice_seed(
        &self,
        world: &Did,
        request: &RequestKey,
        sealed: &[u8],
    ) -> Result<[u8; SEED_LEN], KeyError> {
        let bytes = self.unseal_secret(&dice_seed_associated_data(world, request), sealed)?;
        <[u8; SEED_LEN]>::try_from(bytes.as_slice()).map_err(|_| KeyError::Unseal)
    }

    pub(crate) fn unseal_reserved(
        &self,
        reservation: &str,
        purpose: Purpose,
        sealed: &[u8],
    ) -> Result<KeyData, KeyError> {
        self.unseal_for(&format!("reservation/{reservation}"), purpose, sealed)
    }

    fn unseal_for(&self, subject: &str, purpose: Purpose, sealed: &[u8]) -> Result<KeyData, KeyError> {
        let bytes = self.unseal_secret(&associated_data(subject, purpose), sealed)?;
        Ok(KeyData::new(purpose.key_type(), bytes))
    }

    fn unseal_secret(&self, context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, KeyError> {
        let (&format, rest) = sealed.split_first().ok_or(KeyError::Unseal)?;
        if format != SEALED_FORMAT {
            return Err(KeyError::UnknownFormat(format));
        }
        let (nonce, ciphertext) = rest.split_at_checked(NONCE_LEN).ok_or(KeyError::Unseal)?;
        let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| KeyError::Unseal)?;
        let bytes = self
            .cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad: context,
                },
            )
            .map_err(|_| KeyError::Unseal)?;
        Ok(bytes)
    }
}

/// A new private key for `purpose`.
pub fn generate(purpose: Purpose) -> Result<KeyData, KeyError> {
    generate_key(purpose.key_type()).map_err(|_| KeyError::Generate)
}

fn application_domain(key: &[u8]) -> Vec<u8> {
    [b"motet-application/1/".as_slice(), key].concat()
}

fn world_cursor_domain(actor: &Did) -> String {
    format!("motet-member-worlds/1/{actor}")
}

fn activity_cursor_domain(actor: &Did) -> String {
    format!("motet-activity/1/{actor}")
}

fn associated_data(subject: &str, purpose: Purpose) -> Vec<u8> {
    let mut aad = Vec::with_capacity(subject.len() + 1 + purpose.as_str().len());
    aad.extend_from_slice(subject.as_bytes());
    aad.push(0);
    aad.extend_from_slice(purpose.as_str().as_bytes());
    aad
}

fn push_len_prefixed(aad: &mut Vec<u8>, value: &str) {
    let len = u64::try_from(value.len()).unwrap_or(u64::MAX);
    aad.extend_from_slice(&len.to_le_bytes());
    aad.extend_from_slice(value.as_bytes());
}

fn dice_seed_associated_data(world: &Did, request: &RequestKey) -> Vec<u8> {
    let mut aad = Vec::with_capacity(128);
    aad.extend_from_slice(DICE_SEED_DOMAIN);
    push_len_prefixed(&mut aad, world.as_str());
    match &request.audience {
        Audience::Public => aad.push(0),
        Audience::Space { space } => {
            aad.push(1);
            push_len_prefixed(&mut aad, space.as_str());
        }
    }
    push_len_prefixed(&mut aad, request.author.as_str());
    push_len_prefixed(&mut aad, &request.collection);
    push_len_prefixed(&mut aad, &request.rkey);
    aad.push(DICE_SEED_SENTINEL);
    aad
}
