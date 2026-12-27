//! Away is a player's choice, not a World action. Keep it out of the GM
//! audit, signed repos and Spaces. Only a member's explicit list request
//! returns another player's entry.

use atproto_lexicon::validation::ValidateFlags;
use atproto_lexicon::validation::syntax::{validate_datetime, validate_did, validate_record_key};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use motet_lexicons::at_motet_pilot_play_away::{AwayInput, AwayOutput, Entry, NSID};
use motet_rules::Did;
use motet_xrpc::server::Service;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use sha2::{Digest as _, Sha256};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::authorization::{Actor, require_active_world};
use crate::keys::KeyError;
use crate::membership::Roster;
use crate::shard::{Handle, Op, Txn, TxnError};
use crate::spaces::{self, SpaceError};
use crate::store::keys;
use crate::{management, member_overview};

const MAX_ENTRIES: usize = 256;

pub(crate) const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::Service,
    max_body: 8192,
};

pub(crate) const MEMBER_METHOD: Method = Method {
    nsid: motet_lexicons::at_motet_pilot_play_memberaway::NSID,
    ..METHOD
};

#[derive(Clone, Copy)]
enum Audience {
    Public,
    MembersOnly,
}

impl Audience {
    fn operation(self, world: &Did, actor: &Did, op: &str) -> Vec<u8> {
        if matches!(self, Self::Public) {
            return keys::away_operation(world, actor, op);
        }
        // The client may have included private text in the operation ID.
        let digest = Sha256::new()
            .chain_update(actor.as_str())
            .chain_update(b"/")
            .chain_update(op)
            .finalize();
        let mut private = format!("u/{world}/member-away-op/").into_bytes();
        private.extend_from_slice(&digest);
        private
    }
}

#[must_use]
pub(crate) fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    register_for(service, shard, Audience::Public)
}

#[must_use]
pub(crate) fn register_member<S: Clone + Send + Sync + 'static>(service: Service<S>, shard: &Handle) -> Service<S> {
    register_for(service, shard, Audience::MembersOnly)
}

fn register_for<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    shard: &Handle,
    audience: Audience,
) -> Service<S> {
    let method = match audience {
        Audience::Public => METHOD,
        Audience::MembersOnly => MEMBER_METHOD,
    };
    let nsid = method.nsid;
    let shard = shard.clone();
    service.method(method, move |_, caller, input| {
        let shard = shard.clone();
        async move {
            if !matches!(&caller, Caller::Service { lxm, .. } if lxm == nsid) {
                return Err(XrpcError::AuthRequired);
            }
            let request: AwayInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
            // An explicit null date is not consent to an indefinite absence.
            // Decode typed fields first so duplicate keys are still rejected.
            if input.body.windows(4).any(|s| s == b"null") {
                let fields: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_slice(&input.body).map_err(|_| invalid())?;
                if fields.values().any(serde_json::Value::is_null) {
                    return Err(invalid());
                }
            }
            if !input.params.is_empty() || !valid(&request) {
                return Err(invalid());
            }
            let actor = Actor::from_caller(caller, Did::new(&request.world)).map_err(error)?;
            let result = shard
                .run(Manage {
                    actor,
                    request,
                    audience,
                })
                .await
                .map_err(|_| XrpcError::Internal)?
                .map_err(error)?;
            Ok(crate::api::no_store(result))
        }
    })
}

fn valid(input: &AwayInput) -> bool {
    let action = input.action.as_str();
    let write = matches!(action, "set" | "clear");
    input.extra.is_empty()
        && validate_did(&input.world).is_ok()
        && (write || matches!(action, "status" | "list"))
        && input.op.is_some() == write
        && input.revision.is_some() == write
        && input.op.as_deref().is_none_or(|op| validate_record_key(op).is_ok())
        && input
            .revision
            .as_deref()
            .is_none_or(|v| (1..=512).contains(&v.len()) && !v.chars().any(char::is_control))
        && input.until.as_deref().is_none_or(|time| {
            action == "set"
                && (time.ends_with('Z') || time.ends_with("+00:00"))
                && validate_datetime(time, ValidateFlags::empty()).is_ok()
        })
        && input.note.as_deref().is_none_or(|note| {
            action == "set"
                && (1..=1200).contains(&note.len())
                && note.trim() == note
                && note.graphemes(true).count() <= 300
                && note.chars().all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
        })
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("invalid Away request".into())
}

#[expect(clippy::needless_pass_by_value, reason = "Result::map_err passes the error by value")]
fn error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotAuthorized => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "Forbidden",
            message: "Away action not allowed".into(),
        },
        SpaceError::Conflict => XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            message: "Away action conflicts with current state".into(),
        },
        SpaceError::Invalid(_) => invalid(),
        _ => XrpcError::Internal,
    }
}

// Both Away and turn replies depend on who asked, even when nobody is
// Away or it is someone else's turn. Keep public responses unchanged.
#[derive(serde::Serialize)]
pub(crate) struct PlayerStatus<T> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<Did>,
    #[serde(flatten)]
    pub(crate) status: T,
}

struct Manage {
    actor: Actor,
    request: AwayInput,
    audience: Audience,
}

impl Op for Manage {
    type Output = PlayerStatus<AwayOutput>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let Self {
            actor,
            mut request,
            audience,
        } = self;
        let world = &actor.world;
        let member = actor.member.as_str();
        // Reads and writes share a method. Spend the token even on status.
        actor.consume(txn).await?;
        if actor.world == actor.member || validate_record_key(member).is_err() {
            return Err(SpaceError::NotAuthorized);
        }
        let roles = match audience {
            Audience::Public => {
                Roster::public(txn, require_active_world(txn, world).await?).await?;
                spaces::access::roles_txn(txn, world, member).await?
            }
            Audience::MembersOnly => {
                let roles = member_overview::require_directory(txn, &actor).await?;
                if !management::current(txn, world).await?.members_only {
                    return Err(SpaceError::NotAuthorized);
                }
                roles
            }
        };
        let role = roles.first().ok_or(SpaceError::NotAuthorized)?;
        let grant = txn.get(&keys::away_role(world, role)).await?;
        let now = Utc::now();
        let mut own = load(txn, world, member).await?;
        if let Some(entry) = &own
            && expired(entry, now)?
        {
            reset(txn, world, member);
            own = None;
        }
        let mut revision = revision(txn, world, member, grant.as_deref()).await?;
        if let Some(op) = &request.op {
            let key = audience.operation(world, &actor.member, op);
            let digest = Sha256::digest(spaces::encode(&request)?);
            if let Some(previous) = txn.get(&key).await? {
                if txn.open_application(&key, &previous)? != digest.as_slice() {
                    return Err(SpaceError::Conflict);
                }
            } else {
                if request.revision.as_ref() != Some(&revision) {
                    return Err(SpaceError::Conflict);
                }
                own = change(txn, world, member, &mut request, now, audience).await?;
                revision = rotate(txn, keys::away_revision(world, member), grant.as_deref())?;
                let receipt = txn.seal_application(&key, &digest)?;
                txn.put(key, receipt.into());
            }
        }
        let entries = if request.action == "list" {
            Some(list(txn, world, now, audience).await?)
        } else {
            None
        };
        let status = AwayOutput {
            world: request.world,
            revision,
            own,
            entries,
            extra: serde_json::Map::new(),
        };
        Ok(PlayerStatus {
            actor: matches!(audience, Audience::MembersOnly).then_some(actor.member),
            status,
        })
    }
}

/// Even an identical membership replacement ends consent. Keep receipts so
/// a late retry can neither restore the entry nor reuse its operation ID.
pub(crate) fn reset(txn: &mut Txn<'_>, world: &Did, member: &str) {
    txn.delete(keys::away(world, member));
    txn.delete(keys::away_revision(world, member));
}

// A role can be recreated with the same CID without rewriting its memberships.
pub(crate) fn role_created(txn: &mut Txn<'_>, world: &Did, role: &str) -> Result<(), SpaceError> {
    txn.put(keys::away_role(world, role), nonce()?);
    Ok(())
}

fn nonce() -> Result<bytes::Bytes, SpaceError> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| TxnError::Key(KeyError::Random))?;
    Ok(bytes::Bytes::copy_from_slice(&id))
}

// Empty forms are outside the bounded Away index. Tie their revision to one
// live role: after a complete loss of access, none of those roles can survive.
fn token(id: &[u8], grant: Option<&[u8]>) -> String {
    grant.map_or_else(
        || URL_SAFE_NO_PAD.encode(id), // Role predates Away.
        |grant| URL_SAFE_NO_PAD.encode(Sha256::new().chain_update(id).chain_update(grant).finalize()),
    )
}

async fn revision(txn: &mut Txn<'_>, world: &Did, member: &str, grant: Option<&[u8]>) -> Result<String, SpaceError> {
    let key = keys::away_revision(world, member);
    txn.get(&key)
        .await?
        .map_or_else(|| rotate(txn, key, grant), |value| Ok(token(&value, grant)))
}

fn rotate(txn: &mut Txn<'_>, key: Vec<u8>, grant: Option<&[u8]>) -> Result<String, SpaceError> {
    let id = nonce()?;
    let revision = token(&id, grant);
    txn.put(key, id);
    Ok(revision)
}

async fn change(
    txn: &mut Txn<'_>,
    world: &Did,
    member: &str,
    request: &mut AwayInput,
    now: DateTime<Utc>,
    audience: Audience,
) -> Result<Option<Entry>, SpaceError> {
    let key = keys::away(world, member);
    if request.action == "clear" {
        txn.delete(key);
        return Ok(None);
    }
    crate::world::require_writable(txn, world).await?;
    // Check the time window only on first execution. A successful set may
    // have expired by the time its caller retries with a fresh token.
    if let Some(time) = &request.until {
        let until =
            DateTime::parse_from_rfc3339(time).map_err(|_| SpaceError::Invalid("invalid return time".into()))?;
        if until <= now || until > now + TimeDelta::days(365) {
            return Err(SpaceError::Invalid("return time outside window".into()));
        }
    }
    let entry = Entry {
        did: member.into(),
        note: request.note.take(),
        until: request.until.take(),
        extra: serde_json::Map::new(),
    };
    let sealed = txn.seal_application(&key, &spaces::encode(&entry)?)?;
    txn.put(key, sealed.into());
    if txn.scan(&keys::away_prefix(world), MAX_ENTRIES + 1).await?.len() > MAX_ENTRIES {
        // At capacity, reclaim expired entries before refusing another player.
        list(txn, world, now, audience).await?;
    }
    Ok(Some(entry))
}

/// The turn caller already checked the World and this member's eligibility.
pub(crate) async fn is_away(txn: &Txn<'_>, world: &Did, member: &Did, now: DateTime<Utc>) -> Result<bool, SpaceError> {
    match load(txn, world, member.as_str()).await? {
        None => Ok(false),
        Some(entry) => Ok(!expired(&entry, now)?),
    }
}

async fn load(txn: &Txn<'_>, world: &Did, member: &str) -> Result<Option<Entry>, SpaceError> {
    let key = keys::away(world, member);
    let Some(value) = txn.get(&key).await? else {
        return Ok(None);
    };
    decode(txn, &key, &value, member).map(Some)
}

fn decode(txn: &Txn<'_>, key: &[u8], value: &[u8], member: &str) -> Result<Entry, SpaceError> {
    let entry: Entry = spaces::decode(&txn.open_application(key, value)?)?;
    if entry.did != member {
        return Err(SpaceError::Conflict);
    }
    Ok(entry)
}

fn expired(entry: &Entry, now: DateTime<Utc>) -> Result<bool, SpaceError> {
    let Some(until) = &entry.until else { return Ok(false) };
    Ok(DateTime::parse_from_rfc3339(until).map_err(|_| SpaceError::Conflict)? <= now)
}

fn indexed_member<'a>(prefix: &[u8], key: &'a [u8]) -> Result<&'a str, SpaceError> {
    key.strip_prefix(prefix)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or(SpaceError::Conflict)
}

// Check the final roles once per withdrawal batch, before anyone can restore
// a retired role. Read only the bounded Away index, never the full roster.
pub(crate) async fn reconcile(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let prefix = keys::away_prefix(world);
    let rows = txn.scan(&prefix, MAX_ENTRIES + 1).await?;
    if rows.len() > MAX_ENTRIES {
        return Err(SpaceError::Conflict);
    }
    for (key, _) in rows {
        let member = indexed_member(&prefix, &key)?;
        if spaces::access::roles_txn(txn, world, member).await?.is_empty() {
            reset(txn, world, member);
        }
    }
    Ok(())
}

async fn list(
    txn: &mut Txn<'_>,
    world: &Did,
    now: DateTime<Utc>,
    audience: Audience,
) -> Result<Vec<Entry>, SpaceError> {
    let prefix = keys::away_prefix(world);
    let rows = txn.scan(&prefix, MAX_ENTRIES + 1).await?;
    let mut entries = Vec::with_capacity(rows.len());
    let mut retained = rows.len();
    for (key, value) in rows {
        let member = indexed_member(&prefix, &key)?;
        let entry = decode(txn, &key, &value, member)?;
        // Private memberships cannot outlive their baseline role. Replacing
        // the membership itself already clears Away in the same transaction.
        if expired(&entry, now)?
            || (matches!(audience, Audience::Public) && spaces::access::roles_txn(txn, world, member).await?.is_empty())
        {
            reset(txn, world, member);
            retained -= 1;
            continue;
        }
        // Losing directory access can hide a member without ending their
        // membership. Hidden rows still count towards the shard limit.
        if matches!(audience, Audience::MembersOnly)
            && member_overview::reader_roles(txn, world, member).await?.is_none()
        {
            continue;
        }
        entries.push(entry);
    }
    if retained > MAX_ENTRIES {
        return Err(SpaceError::Conflict);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeDelta, Utc};
    use proptest::prelude::*;

    use super::{Entry, expired};

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Rounding to seconds or treating the deadline as inclusive can hide a
        /// player too long or reveal their return before the chosen instant.
        #[test]
        fn away_ends_at_the_exact_return_instant(seconds in 0_i64..4_000_000_000, nanos in 0_u32..1_000_000_000) {
            let end = DateTime::<Utc>::from_timestamp(seconds, nanos).expect("ordinary UTC timestamp");
            let entry = Entry {
                did: "did:plc:player".into(),
                until: Some(end.to_rfc3339()),
                note: None,
                extra: serde_json::Map::new(),
            };
            let tick = TimeDelta::nanoseconds(1);
            prop_assert!(!expired(&entry, end - tick).expect("valid return time"));
            prop_assert!(expired(&entry, end).expect("valid return time"));
            prop_assert!(expired(&entry, end + tick).expect("valid return time"));
        }
    }
}
