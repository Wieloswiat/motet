//! Upgrade derived Space state without rewriting signed records or log history.

use atproto_space::{RecordUri, SpaceUri, from_legacy_space_uri};
use bytes::Bytes;
use serde_json::Value;

use super::keys::{PUBLICATIONS, SPACE_CREDENTIAL_EXPIRY, SPACE_DELEGATED_CREDENTIAL_EXPIRY, SPACE_NOTIFY_OUTBOX};
use crate::shard::{Mutation, ShardError};

pub(crate) const MIGRATED: &[u8] = b"meta/space_uris_2026_11_24";
const CREDENTIALS: &[u8] = b"s/credential/";

#[derive(Clone, Copy)]
pub(crate) enum Change {
    MoveKey,
    DropKey,
    DropNotifyIntent,
    DropCredential { expiry: bool, delegated: bool },
    RewriteFields(&'static [&'static str]),
}

pub(crate) const CHANGES: &[(&[u8], Change)] = &[
    (b"s/authority/", Change::RewriteFields(&["/space"])),
    (
        PUBLICATIONS,
        Change::RewriteFields(&["/destination/Space/uri", "/admission/post/uri"]),
    ),
    (
        b"p/receipt/",
        Change::RewriteFields(&["/destination/Space/uri", "/record/uri"]),
    ),
    (b"s/notify/writer/", Change::MoveKey),
    (b"s/notify/revision/", Change::MoveKey),
    (b"s/notify/sequence/", Change::MoveKey),
    (b"s/notify/revoked/", Change::DropKey),
    (b"s/notify/registration/", Change::DropKey),
    (SPACE_NOTIFY_OUTBOX, Change::DropNotifyIntent),
    (
        CREDENTIALS,
        Change::DropCredential {
            expiry: false,
            delegated: false,
        },
    ),
    (
        SPACE_CREDENTIAL_EXPIRY,
        Change::DropCredential {
            expiry: true,
            delegated: false,
        },
    ),
    (
        b"s/delegated-credential/",
        Change::DropCredential {
            expiry: false,
            delegated: true,
        },
    ),
    (
        SPACE_DELEGATED_CREDENTIAL_EXPIRY,
        Change::DropCredential {
            expiry: true,
            delegated: true,
        },
    ),
];

fn canonical_legacy(uri: &str) -> Option<String> {
    let current = from_legacy_space_uri(uri)?;
    (SpaceUri::parse(&current).is_ok() || RecordUri::parse(&current).is_ok()).then_some(current)
}

fn legacy_key_uri(bytes: &[u8]) -> Option<(String, &[u8])> {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    let (space, suffix) = bytes.split_at(end);
    let current = from_legacy_space_uri(std::str::from_utf8(space).ok()?)?;
    SpaceUri::parse(&current).ok()?;
    Some((current, suffix))
}

fn credential_uri(rest: &[u8], expiry: bool, delegated: bool) -> Option<&[u8]> {
    let rest = if expiry { rest.get(8..)? } else { rest };
    let ledger = if delegated {
        rest.splitn(2, |byte| *byte == 0).nth(1)?
    } else {
        rest
    };
    let ledger = if expiry || delegated {
        ledger.strip_prefix(CREDENTIALS)?
    } else {
        ledger
    };
    ledger.splitn(2, |byte| *byte == b'/').nth(1)
}

impl Change {
    /// A move's delete and put share one log entry. A restart can replay them
    /// and then continue with the rows that still have the old form.
    pub(crate) fn rewrite(
        self,
        prefix: &[u8],
        key: Bytes,
        value: Bytes,
        out: &mut Vec<Mutation>,
    ) -> Result<(), ShardError> {
        let Some(rest) = key.strip_prefix(prefix) else {
            return Ok(());
        };
        let delete = match self {
            Self::MoveKey => {
                let Some((current, suffix)) = legacy_key_uri(rest) else {
                    return Ok(());
                };
                let mut new_key = Vec::with_capacity(prefix.len() + current.len() + suffix.len());
                new_key.extend_from_slice(prefix);
                new_key.extend_from_slice(current.as_bytes());
                new_key.extend_from_slice(suffix);
                out.push(Mutation {
                    key: new_key.into(),
                    value: Some(value),
                });
                true
            }
            // Old credentials and subscribers cannot authenticate on the new wire protocol.
            Self::DropKey => legacy_key_uri(rest).is_some(),
            Self::DropCredential { expiry, delegated } => credential_uri(rest, expiry, delegated)
                .and_then(legacy_key_uri)
                .is_some(),
            Self::DropNotifyIntent => {
                let row = decode(&key, &value)?;
                row.get("space")
                    .and_then(Value::as_str)
                    .and_then(canonical_legacy)
                    .is_some()
            }
            Self::RewriteFields(fields) => {
                if let Some(value) = rewrite_fields(fields, &key, &value)? {
                    out.push(Mutation {
                        key,
                        value: Some(value),
                    });
                }
                return Ok(());
            }
        };
        if delete {
            out.push(Mutation { key, value: None });
        }
        Ok(())
    }
}

fn rewrite_fields(fields: &[&str], key: &[u8], value: &[u8]) -> Result<Option<Bytes>, ShardError> {
    let mut row = decode(key, value)?;
    let mut changed = false;
    for path in fields {
        if let Some(field) = row.pointer_mut(path)
            && let Some(current) = field.as_str().and_then(canonical_legacy)
        {
            *field = current.into();
            changed = true;
        }
    }
    if changed {
        let value = serde_json::to_vec(&row).map_err(|error| bad_state(key, &error))?;
        return Ok(Some(value.into()));
    }
    Ok(None)
}

fn decode(key: &[u8], value: &[u8]) -> Result<Value, ShardError> {
    serde_json::from_slice(value).map_err(|error| bad_state(key, &error))
}

fn bad_state(key: &[u8], error: &serde_json::Error) -> ShardError {
    ShardError::BadState {
        key: key.escape_ascii().to_string(),
        reason: error.to_string(),
    }
}
