//! Space writer tracking, subscriptions and durable notification delivery.
//!
//! Adapted from atproto-pds `src/space/{notify,sequencer,write_delivery,
//! deletion_delivery,revocation,revoke,recipient}.rs` and
//! `src/http/space_handlers.rs` at revision 09a868cd (MIT).
//! Motet commits every intent with its state change, uses the shard's single
//! writer instead of SQL, and delivers only through motet-net outside an Op.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_record::tid::Tid;
use atproto_space::credential::{CLOCK_SKEW_SECS, SPACE_CREDENTIAL_MAX_AGE_SECS, SpaceCredential};
use atproto_space::set_hash::{LtHash, SetHash};
use atproto_space::{LexBytes, SpaceUri};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use motet_lexicons::Record;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_lexicons::group_opensocial_permissions::Permissions;
use motet_lexicons::group_opensocial_role::Role;
use motet_net::Fetcher;
use motet_rules::Did;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;
use url::Url;

use super::{AccessRecord, SpaceError, SpaceInfo, SpaceWrite, access_txn, decode, encode, info_txn, storage};
use crate::keys::Purpose;
use crate::shard::{Handle, Op, SubmitError, Txn};
use crate::store::{Reader, keys};

pub const NOTIFY_REPO_UPDATE_NSID: &str = "com.atproto.space.notifyRepoUpdate";
pub const NOTIFY_CREDENTIALS_REVOKED_NSID: &str = "com.atproto.space.notifyCredentialsRevoked";
const NOTIFY_SPACE_UPDATE_NSID: &str = "com.atproto.space.notifySpaceUpdate";
const CONFIRM_REGISTRATION_NSID: &str = "com.atproto.space.confirmRegistration";
const NOTICE_RETENTION_MS: u64 = 72 * 60 * 60 * 1000;
const REVOCATION_RETENTION_SECS: u64 = SPACE_CREDENTIAL_MAX_AGE_SECS + 2 * CLOCK_SKEW_SECS;
const PAGE_SIZE: usize = 100;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyRepoUpdate {
    pub space: String,
    pub repo: String,
    pub repo_rev: String,
    pub data: LexBytes,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "$type", rename_all_fields = "camelCase")]
enum SpaceUpdate {
    #[serde(rename = "com.atproto.space.defs#repoWrite")]
    RepoWrite {
        repo: String,
        repo_rev: String,
        data: LexBytes,
        space_rev: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        prev_space_rev: Option<String>,
    },
    #[serde(rename = "com.atproto.space.defs#repoRemoved")]
    RepoRemoved {
        repo: String,
        space_rev: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        prev_space_rev: Option<String>,
    },
    #[serde(rename = "com.atproto.space.notifySpaceUpdate#spaceDeleted")]
    Deleted,
    #[serde(rename = "com.atproto.space.notifySpaceUpdate#registrationExpired")]
    RegistrationExpired { space_rev: String },
}

impl SpaceUpdate {
    fn space_rev(&self) -> Option<&str> {
        match self {
            Self::RepoWrite { space_rev, .. }
            | Self::RepoRemoved { space_rev, .. }
            | Self::RegistrationExpired { space_rev } => Some(space_rev),
            Self::Deleted => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct WritersPage {
    // Only RepoWrite and RepoRemoved appear here, without prevSpaceRev.
    repos: Vec<SpaceUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct RepoRef {
    did: String,
    repo_rev: String,
    data: LexBytes,
    space_rev: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Writer {
    generation: String,
    repo: RepoRef,
    // Keep the last repo revision so delayed writes cannot undo a removal.
    #[serde(default)]
    removed: bool,
}

impl Writer {
    fn update(self, prev_space_rev: Option<String>) -> SpaceUpdate {
        let RepoRef {
            did: repo,
            repo_rev,
            data,
            space_rev,
        } = self.repo;
        if self.removed {
            SpaceUpdate::RepoRemoved {
                repo,
                space_rev,
                prev_space_rev,
            }
        } else {
            SpaceUpdate::RepoWrite {
                repo,
                repo_rev,
                data,
                space_rev,
                prev_space_rev,
            }
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Sequence {
    generation: String,
    rev: String,
}

#[derive(Deserialize)]
pub struct NotifyRequest {
    pub endpoint: String,
    pub token: String,
}

impl std::fmt::Debug for NotifyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotifyRequest").finish_non_exhaustive()
    }
}

pub(super) struct Subscription {
    id: String,
    endpoint: String,
    token: String,
}

impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription").finish_non_exhaustive()
    }
}

#[derive(Deserialize, Serialize)]
struct Registration {
    endpoint: String,
    token: String,
    generation: String,
    credential_jti: String,
    expires: u64,
    expiry_notified: bool,
}

#[derive(Deserialize, Serialize)]
enum Notification {
    Syncer {
        token: String,
        credential_jti: String,
        update: SpaceUpdate,
    },
    Revoked {
        credentials: Vec<String>,
    },
}

impl Notification {
    const fn method(&self) -> &'static str {
        match self {
            Self::Syncer { .. } => NOTIFY_SPACE_UPDATE_NSID,
            Self::Revoked { .. } => NOTIFY_CREDENTIALS_REVOKED_NSID,
        }
    }

    fn body(&self, space: &SpaceUri) -> Result<Vec<u8>, SpaceError> {
        Ok(match self {
            Self::Syncer { token, update, .. } => serde_json::to_vec(&serde_json::json!({
                "space": space, "token": token, "update": update,
            }))?,
            Self::Revoked { credentials } => serde_json::to_vec(&serde_json::json!({
                "space": space, "credentials": credentials,
            }))?,
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Intent {
    id: String,
    space: SpaceUri,
    generation: String,
    /// A registration ID for syncers, or the writer DID for credential revocations.
    audience: String,
    /// For an admission read, retain the repo host that received the credential.
    /// `None` resolves the recipient's current `#atproto_pds` at delivery time.
    endpoint: Option<String>,
    notification: Notification,
    deadline_ms: u64,
    due_ms: u64,
    attempts: u32,
}

fn now_ms() -> Result<u64, SpaceError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| SpaceError::Invalid(format!("system clock precedes Unix epoch: {error}")))?;
    u64::try_from(elapsed.as_millis()).map_err(|error| SpaceError::Invalid(error.to_string()))
}

fn deadline_ms(expires: i64) -> u64 {
    u64::try_from(expires).unwrap_or(0).saturating_mul(1000)
}

fn callback_url(fetcher: &Fetcher, endpoint: &str, method: &str) -> Result<Url, SpaceError> {
    let invalid = || SpaceError::Invalid("notify.endpoint must be a deliverable HTTP(S) base URL".into());
    let mut url = Url::parse(endpoint).map_err(|_| invalid())?;
    if !(url.scheme() == "https" || (fetcher.allows_private_network() && url.scheme() == "http"))
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    fetcher.check_destination(&url).map_err(|_| invalid())?;
    url.path_segments_mut()
        .map_err(|()| invalid())?
        .pop_if_empty()
        .extend(["xrpc", method]);
    Ok(url)
}

pub(super) fn validate(fetcher: &Fetcher, request: NotifyRequest) -> Result<Subscription, SpaceError> {
    if request.token.is_empty() || request.token.chars().count() > 512 {
        return Err(SpaceError::Invalid("notify.token must be 1 to 512 characters".into()));
    }
    callback_url(fetcher, &request.endpoint, CONFIRM_REGISTRATION_NSID)?;
    // Frame the pair without putting the secret in a store key.
    let mut digest = Sha256::new();
    digest.update((request.endpoint.len() as u64).to_be_bytes());
    digest.update(request.endpoint.as_bytes());
    digest.update(request.token.as_bytes());
    Ok(Subscription {
        id: URL_SAFE_NO_PAD.encode(digest.finalize()),
        endpoint: request.endpoint,
        token: request.token,
    })
}

pub(super) async fn confirm(fetcher: &Fetcher, space: &SpaceUri, subscription: &Subscription) -> bool {
    #[derive(Deserialize)]
    struct Confirmation {
        challenge: String,
    }

    let Ok(url) = callback_url(fetcher, &subscription.endpoint, CONFIRM_REGISTRATION_NSID) else {
        return false;
    };
    let mut entropy = [0; 32];
    if getrandom::fill(&mut entropy).is_err() {
        return false;
    }
    let challenge = URL_SAFE_NO_PAD.encode(entropy);
    let Ok(mut response) = fetcher
        .client()
        .post(url)
        .header("content-type", "application/json")
        .body(serde_json::json!({"space": space, "token": subscription.token, "challenge": challenge}).to_string())
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    let limit = fetcher.max_response_bytes().min(1024);
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if (body.len() as u64).saturating_add(chunk.len() as u64) <= limit => {
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            _ => return false,
        }
    }
    serde_json::from_slice::<Confirmation>(&body).is_ok_and(|reply| reply.challenge == challenge)
}

pub(super) async fn registered(
    txn: &Txn<'_>,
    space: &SpaceUri,
    generation: &str,
    subscription: &Subscription,
) -> Result<bool, SpaceError> {
    Ok(registration(txn, space, &subscription.id)
        .await?
        .is_some_and(|row| row.generation == generation))
}

async fn registration(txn: &Txn<'_>, space: &SpaceUri, id: &str) -> Result<Option<Registration>, SpaceError> {
    txn.get(&keys::space_notify_registration(space, id))
        .await?
        .as_deref()
        .map(decode)
        .transpose()
}

pub(super) fn register(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    generation: &str,
    subscription: Subscription,
    credential: &SpaceCredential,
) -> Result<String, SpaceError> {
    let row = Registration {
        endpoint: subscription.endpoint,
        token: subscription.token,
        generation: generation.to_owned(),
        credential_jti: credential.jti.clone(),
        expires: credential.exp,
        expiry_notified: false,
    };
    txn.put(keys::space_notify_registration(space, &subscription.id), encode(&row)?);
    Ok(subscription.id)
}

pub(super) fn withdraw(txn: &mut Txn<'_>, space: &SpaceUri, subscription: &Subscription) {
    txn.delete(keys::space_notify_registration(space, &subscription.id));
}

pub(super) async fn withdraw_revoked(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    id: &str,
    jti: &str,
) -> Result<(), SpaceError> {
    if registration(txn, space, id)
        .await?
        .is_some_and(|row| row.credential_jti == jti)
    {
        txn.delete(keys::space_notify_registration(space, id));
    }
    Ok(())
}

async fn resolve_repo_host(resolver: &dyn IdentityResolver, did: &str) -> Result<String, SpaceError> {
    let document = resolver
        .resolve(did)
        .await
        .map_err(|error| SpaceError::Invalid(error.to_string()))?;
    if document.id != did {
        return Err(SpaceError::Invalid("DID document belongs to another account".into()));
    }
    let endpoint = document
        .service
        .iter()
        .find(|entry| entry.id == "#atproto_pds" || entry.id.strip_prefix(did) == Some("#atproto_pds"))
        .and_then(|entry| entry.service_endpoint.as_uri())
        .ok_or_else(|| SpaceError::ServiceNotResolvable("DID document has no #atproto_pds endpoint".into()))?;
    validate_service_endpoint(endpoint).map_err(|error| SpaceError::Invalid(error.to_string()))?;
    Ok(endpoint.to_owned())
}

/// Record a local commit and its durable notification intents in the same Op.
/// The writer must still have write access, even for a duplicate revision.
pub async fn record_write(txn: &mut Txn<'_>, space: &SpaceUri, writer: &str, rev: &str) -> Result<(), SpaceError> {
    let state = storage::current_state_txn(txn, &Did::new(writer), space).await?;
    if state.rev.as_deref() != Some(rev) {
        return Err(SpaceError::Conflict);
    }
    let hash = state
        .set_hash
        .ok_or_else(|| SpaceError::Invalid("Space repo has no commitment state".into()))?;
    let data = LtHash::from_state_bytes(&hash)?.digest();
    accept_write(txn, space, writer, rev, data).await
}

/// Receive a writer's service-authenticated notification. HTTP verifies the signature and method;
/// this boundary binds the verified issuer/audience and rechecks write access atomically.
pub async fn receive_write(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    issuer: &str,
    audience: &str,
    payload: NotifyRepoUpdate,
) -> Result<(), SpaceError> {
    if issuer != payload.repo
        || payload.space != space.to_string()
        || (audience != space.space_did && audience != format!("{}#atproto_pds", space.space_did))
    {
        return Err(SpaceError::NotAuthorized);
    }
    accept_write(txn, space, &payload.repo, &payload.repo_rev, payload.data.0).await
}

async fn accept_write(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    writer: &str,
    rev: &str,
    data: Vec<u8>,
) -> Result<(), SpaceError> {
    if !access_txn(txn, space, Some(writer)).await?.write {
        return Err(SpaceError::NotAuthorized);
    }
    let now = now_ms()?;
    let tid = Tid::decode(rev).map_err(|error| SpaceError::Invalid(format!("repoRev is not a TID: {error}")))?;
    if tid.timestamp_micros() > now.saturating_add(300_000).saturating_mul(1000) {
        return Err(SpaceError::FutureRev);
    }
    if data.len() != 32 {
        return Err(SpaceError::Invalid("commit data must be a 32-byte digest".into()));
    }
    let current = info_txn(txn, space).await?;
    let writer_key = keys::space_notify_writer(space, writer);
    if let Some(stored) = txn.get(&writer_key).await? {
        let stored: Writer = decode(&stored)?;
        if stored.generation == current.generation && rev <= stored.repo.repo_rev.as_str() {
            return Ok(());
        }
        txn.delete(keys::space_notify_revision(space, &stored.repo.space_rev));
    }
    sequence_writer(
        txn,
        space,
        Writer {
            generation: current.generation,
            repo: RepoRef {
                did: writer.to_owned(),
                repo_rev: rev.to_owned(),
                data: LexBytes(data),
                space_rev: String::new(),
            },
            removed: false,
        },
        now,
    )
    .await
}

#[derive(Default)]
pub(super) struct AccessChanges {
    current_space: bool,
    world: bool,
    members: BTreeSet<String>,
}

impl AccessChanges {
    pub(super) fn from_writes(writes: &[SpaceWrite]) -> Self {
        let mut changes = Self::default();
        for write in writes {
            match write.collection.as_str() {
                AccessRecord::NSID => changes.current_space = true,
                Membership::NSID => {
                    changes.members.insert(write.rkey.clone());
                }
                Role::NSID | Permissions::NSID => changes.world = true,
                _ => {}
            }
        }
        changes
    }

    pub(super) fn affects_access(&self) -> bool {
        self.current_space || self.world || !self.members.is_empty()
    }
}

/// Membership deltas check only the named members; a broad policy change checks existing writers.
pub(super) async fn reconcile_writers(
    txn: &mut Txn<'_>,
    changed_space: &SpaceUri,
    changes: &AccessChanges,
) -> Result<(), SpaceError> {
    if changes.world || !changes.members.is_empty() {
        for (_, value) in txn
            .scan(&keys::space_inventory(&Did::new(&changed_space.space_did)), usize::MAX)
            .await?
        {
            let state: SpaceInfo = decode(&value)?;
            if state.deleted {
                continue;
            }
            if changes.world || (changes.current_space && state.space == *changed_space) {
                reconcile_space_writers(txn, &state).await?;
            } else {
                for member in &changes.members {
                    if let Some(value) = txn.get(&keys::space_notify_writer(&state.space, member)).await? {
                        remove_denied_writer(txn, &state, decode(&value)?).await?;
                    }
                }
            }
        }
    } else if changes.current_space {
        let state = info_txn(txn, changed_space).await?;
        reconcile_space_writers(txn, &state).await?;
    }
    Ok(())
}

async fn reconcile_space_writers(txn: &mut Txn<'_>, state: &SpaceInfo) -> Result<(), SpaceError> {
    for (_, value) in txn.scan(&keys::space_notify_writers(&state.space), usize::MAX).await? {
        remove_denied_writer(txn, state, decode(&value)?).await?;
    }
    Ok(())
}

async fn remove_denied_writer(txn: &mut Txn<'_>, state: &SpaceInfo, mut row: Writer) -> Result<(), SpaceError> {
    if row.generation != state.generation
        || row.removed
        || row.repo.did == state.space.space_did
        || access_txn(txn, &state.space, Some(&row.repo.did)).await?.write
    {
        return Ok(());
    }
    txn.delete(keys::space_notify_revision(&state.space, &row.repo.space_rev));
    row.removed = true;
    sequence_writer(txn, &state.space, row, now_ms()?).await
}

pub(super) async fn read_sequence(
    txn: &Txn<'_>,
    space: &SpaceUri,
    generation: &str,
) -> Result<Option<String>, SpaceError> {
    Ok(txn
        .get(&keys::space_notify_sequence(space))
        .await?
        .as_deref()
        .map(decode::<Sequence>)
        .transpose()?
        .filter(|sequence| sequence.generation == generation)
        .map(|sequence| sequence.rev))
}

/// Return the most recent writer-set revision of this Space generation.
pub async fn space_rev(txn: &Txn<'_>, space: &SpaceUri) -> Result<Option<String>, SpaceError> {
    let current = info_txn(txn, space).await?;
    read_sequence(txn, space, &current.generation).await
}

async fn sequence_writer(txn: &mut Txn<'_>, space: &SpaceUri, mut row: Writer, now: u64) -> Result<(), SpaceError> {
    let previous = read_sequence(txn, space, &row.generation).await?;
    let next = match previous.as_deref() {
        Some(previous) => {
            Tid::next_after(&Tid::decode(previous).map_err(|error| SpaceError::Invalid(error.to_string()))?)
        }
        None => Tid::new(),
    }
    .to_string();
    row.repo.space_rev.clone_from(&next);
    let encoded = encode(&row)?;
    txn.put(keys::space_notify_writer(space, &row.repo.did), encoded.clone());
    txn.put(keys::space_notify_revision(space, &next), encoded);
    txn.put(
        keys::space_notify_sequence(space),
        encode(&Sequence {
            generation: row.generation.clone(),
            rev: next.clone(),
        })?,
    );
    let generation = row.generation.clone();
    let update = row.update(previous);
    for (key, value) in txn.scan(&keys::space_notify_registrations(space), usize::MAX).await? {
        let mut recipient: Registration = decode(&value)?;
        if recipient.generation != generation {
            continue;
        }
        let (update, deadline) = if recipient.expires.saturating_mul(1000) > now {
            (update.clone(), recipient.expires.saturating_mul(1000))
        } else if recipient.expiry_notified {
            continue;
        } else {
            recipient.expiry_notified = true;
            txn.put(key.to_vec(), encode(&recipient)?);
            (
                SpaceUpdate::RegistrationExpired {
                    space_rev: next.clone(),
                },
                now.saturating_add(NOTICE_RETENTION_MS),
            )
        };
        let id = registration_id(space, &key)?;
        queue_syncer(txn, space, id, recipient, update, now, deadline)?;
    }
    Ok(())
}

fn registration_id<'a>(space: &SpaceUri, key: &'a [u8]) -> Result<&'a str, SpaceError> {
    let prefix = keys::space_notify_registrations(space);
    key.strip_prefix(prefix.as_slice())
        .and_then(|id| std::str::from_utf8(id).ok())
        .ok_or_else(|| SpaceError::Invalid("invalid notification registration key".into()))
}

fn queue_syncer(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    id: &str,
    recipient: Registration,
    update: SpaceUpdate,
    now: u64,
    deadline: u64,
) -> Result<(), SpaceError> {
    enqueue(
        txn,
        &Intent {
            id: Tid::new().to_string(),
            space: space.clone(),
            generation: recipient.generation,
            audience: id.to_owned(),
            endpoint: Some(recipient.endpoint),
            notification: Notification::Syncer {
                token: recipient.token,
                credential_jti: recipient.credential_jti,
                update,
            },
            deadline_ms: deadline,
            due_ms: now,
            attempts: 0,
        },
    )
}

/// Read a page in the same Op that rechecks its credential, with no revocation race.
pub async fn list_writers_txn(
    txn: &Txn<'_>,
    space: &SpaceUri,
    cursor: Option<&str>,
    limit: usize,
) -> Result<WritersPage, SpaceError> {
    let current = info_txn(txn, space).await?;
    if current.deleted {
        return Err(SpaceError::Deleted);
    }
    if cursor.is_some_and(|cursor| Tid::decode(cursor).is_err()) {
        return Err(SpaceError::Invalid("cursor is not a TID".into()));
    }
    let limit = limit.clamp(1, 1000);
    let mut repos = Vec::with_capacity(limit);
    // Txn exposes prefix scans, not cursor seeks. Keep authorization in the same view as the page.
    for (_, value) in txn.scan(&keys::space_notify_revisions(space), usize::MAX).await? {
        let writer: Writer = decode(&value)?;
        if cursor.is_some_and(|cursor| writer.repo.space_rev.as_str() <= cursor)
            || writer.generation != current.generation
        {
            continue;
        }
        if writer.removed || access_txn(txn, space, Some(&writer.repo.did)).await?.write {
            repos.push(writer.update(None));
            if repos.len() == limit {
                break;
            }
        }
    }
    let cursor = repos.last().and_then(SpaceUpdate::space_rev).map(str::to_owned);
    Ok(WritersPage { repos, cursor })
}

/// Drop a deleted World's undelivered notices. Its signing key goes with it.
pub(crate) async fn discard(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    for (key, value) in txn.scan(keys::SPACE_NOTIFY_OUTBOX, usize::MAX).await? {
        if decode::<Intent>(&value)?.space.space_did == world.as_str() {
            txn.delete(key.into());
        }
    }
    Ok(())
}

/// Include lapsed syncers. Every intent retains the generation so recreation cancels it.
pub async fn queue_deletion(txn: &mut Txn<'_>, space: &SpaceUri, generation: &str) -> Result<(), SpaceError> {
    let current = info_txn(txn, space).await?;
    if !current.deleted || current.generation != generation {
        return Err(SpaceError::Conflict);
    }
    let now = now_ms()?;
    for (key, value) in txn.scan(&keys::space_notify_registrations(space), usize::MAX).await? {
        let recipient: Registration = decode(&value)?;
        if recipient.generation == generation {
            queue_syncer(
                txn,
                space,
                registration_id(space, &key)?,
                recipient,
                SpaceUpdate::Deleted,
                now,
                now.saturating_add(NOTICE_RETENTION_MS),
            )?;
        }
        txn.delete(key.to_vec());
    }
    Ok(())
}

/// Revoke locally and queue every remote writer's repo host before the credential ledger commits.
/// Unresolved hosts remain queued until the credential deadline; no network runs in this Op.
pub async fn queue_revocation(txn: &mut Txn<'_>, space: &SpaceUri, jti: &str, expires: i64) -> Result<(), SpaceError> {
    if jti.is_empty() {
        return Err(SpaceError::Invalid("credential jti must not be empty".into()));
    }
    let now = now_ms()?;
    store_revocation(txn, space, jti, now).await?;
    if deadline_ms(expires) <= now {
        return Ok(());
    }
    let current = info_txn(txn, space).await?;
    for (_, value) in txn.scan(&keys::space_notify_writers(space), usize::MAX).await? {
        let writer: Writer = decode(&value)?;
        if writer.generation != current.generation
            || txn
                .get(&keys::sealed_key(&Did::new(&writer.repo.did), Purpose::Signing))
                .await?
                .is_some()
        {
            continue;
        }
        enqueue(
            txn,
            &Intent {
                id: Tid::new().to_string(),
                space: space.clone(),
                generation: current.generation.clone(),
                audience: writer.repo.did,
                endpoint: None,
                notification: Notification::Revoked {
                    credentials: vec![jti.to_owned()],
                },
                deadline_ms: deadline_ms(expires),
                due_ms: now,
                attempts: 0,
            },
        )?;
    }
    Ok(())
}

// Queue before the credential leaves the writer, so a dropped request or a
// restarted process still retires it. Moving it forward is idempotent.
pub(super) fn schedule_admission_revocation(
    txn: &mut Txn<'_>,
    issued: &super::credentials::IssuedCredential,
    retire_now: bool,
) -> Result<(), SpaceError> {
    let read = issued.admission.as_ref().ok_or(SpaceError::NotAuthorized)?;
    let now = now_ms()?;
    let jti = &issued.claims.jti;
    let scheduled = read.retire_at.saturating_mul(1000);
    let deadline = issued
        .claims
        .exp
        .saturating_add(atproto_space::credential::CLOCK_SKEW_SECS)
        .saturating_mul(1000);
    if retire_now && now < scheduled {
        txn.delete(keys::space_notify_outbox(scheduled, jti));
    }
    if (retire_now && now >= scheduled) || now >= deadline {
        // The original notification is due or already delivered.
        return Ok(());
    }
    enqueue(
        txn,
        &Intent {
            id: jti.clone(),
            space: issued.space.clone(),
            generation: issued.generation.clone(),
            audience: issued.member.clone().ok_or(SpaceError::NotAuthorized)?,
            endpoint: Some(read.endpoint.clone()),
            notification: Notification::Revoked {
                credentials: vec![jti.clone()],
            },
            deadline_ms: deadline,
            due_ms: if retire_now { now } else { scheduled },
            attempts: 0,
        },
    )
}

async fn store_revocation(txn: &mut Txn<'_>, space: &SpaceUri, jti: &str, now: u64) -> Result<(), SpaceError> {
    let key = keys::space_notify_revoked(space, jti);
    let previous = txn
        .get(&key)
        .await?
        .map(|bytes| decode::<u64>(&bytes))
        .transpose()?
        .unwrap_or(0);
    let expires = now.saturating_add(REVOCATION_RETENTION_SECS * 1000).max(previous);
    txn.put(key, encode(&expires)?);
    Ok(())
}

/// Accept only the authenticated authority. HTTP also verifies the method and a hosted bare-DID audience.
pub async fn receive_revocation(
    txn: &mut Txn<'_>,
    space: &SpaceUri,
    issuer: &str,
    jtis: &[String],
) -> Result<(), SpaceError> {
    if issuer != space.space_did {
        return Err(SpaceError::NotAuthorized);
    }
    if jtis.is_empty() || jtis.len() > 100 || jtis.iter().any(String::is_empty) {
        return Err(SpaceError::Invalid(
            "credentials must name 1 to 100 nonempty jtis".into(),
        ));
    }
    let now = now_ms()?;
    for jti in jtis {
        store_revocation(txn, space, jti, now).await?;
    }
    Ok(())
}

pub async fn is_revoked(reader: &Reader, space: &SpaceUri, jti: &str) -> Result<bool, SpaceError> {
    let expires = reader.get(&keys::space_notify_revoked(space, jti)).await?;
    revoked_at(expires.as_deref(), now_ms()?)
}

pub async fn is_revoked_txn(txn: &Txn<'_>, space: &SpaceUri, jti: &str) -> Result<bool, SpaceError> {
    let expires = txn.get(&keys::space_notify_revoked(space, jti)).await?;
    revoked_at(expires.as_deref(), now_ms()?)
}

fn revoked_at(expires: Option<&[u8]>, now: u64) -> Result<bool, SpaceError> {
    Ok(expires
        .map(decode::<u64>)
        .transpose()?
        .is_some_and(|expires| expires > now))
}

fn enqueue(txn: &mut Txn<'_>, intent: &Intent) -> Result<(), SpaceError> {
    txn.put(keys::space_notify_outbox(intent.due_ms, &intent.id), encode(intent)?);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum NotifyTaskError {
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error(transparent)]
    Submit(#[from] SubmitError),
}

/// Start one delivery task per shard. Await the returned task and propagate errors;
/// aborting it is safe because an unacknowledged delivery remains in the durable outbox.
#[must_use]
pub fn spawn(
    handle: Handle,
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
) -> JoinHandle<Result<(), NotifyTaskError>> {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            deliver_due(&handle, &fetcher, resolver.as_ref()).await?;
        }
    })
}

/// Deliver a bounded page. State reads and network I/O happen outside the writer;
/// prepare/finish operations recheck the persisted intent before acting on it.
pub async fn deliver_due(
    handle: &Handle,
    fetcher: &Fetcher,
    resolver: &dyn IdentityResolver,
) -> Result<(), NotifyTaskError> {
    let now = now_ms()?;
    let rows = handle
        .reader()
        .scan(keys::SPACE_NOTIFY_OUTBOX, None, PAGE_SIZE)
        .await
        .map_err(SpaceError::from)?;
    for (key, _) in rows {
        let due = keys::space_notify_due(&key)
            .ok_or_else(|| SpaceError::Invalid("invalid notification outbox key".into()))?;
        if due > now {
            break;
        }
        let prepared = handle
            .run(Prepare {
                key: key.to_vec(),
                now_ms: now_ms()?,
            })
            .await??;
        let Some(intent) = prepared else { continue };
        let result = deliver(handle.reader(), fetcher, resolver, &intent).await?;
        handle
            .run(Finish {
                key: key.to_vec(),
                intent,
                result,
                now_ms: now_ms()?,
            })
            .await??;
    }
    Ok(())
}

struct Prepare {
    key: Vec<u8>,
    now_ms: u64,
}

impl Op for Prepare {
    type Output = Option<Intent>;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        let Some(value) = txn.get(&self.key).await? else {
            return Ok(None);
        };
        let intent: Intent = decode(&value)?;
        if intent.due_ms > self.now_ms {
            return Ok(None);
        }
        // Old subscriptions can outlive a change of host or account status.
        // Retire them before delivery, without dropping credential revocations.
        if let Notification::Syncer { credential_jti, .. } = &intent.notification
            && txn
                .get(&keys::members_only_scenes(&Did::new(&intent.space.space_did)))
                .await?
                .is_some()
        {
            withdraw_revoked(txn, &intent.space, &intent.audience, credential_jti).await?;
            txn.delete(self.key);
            return Ok(None);
        }
        if let (Some(_), Notification::Revoked { credentials }) = (&intent.endpoint, &intent.notification) {
            for jti in credentials {
                super::credentials::mark_admission_revoked(txn, &intent.space, jti).await?;
            }
        }
        let reason = if intent.deadline_ms <= self.now_ms {
            retire_expiry_notice(txn, &intent).await?;
            Some("notification deadline expired")
        } else {
            stale_reason(txn, &intent, self.now_ms).await?
        };
        if let Some(reason) = reason {
            tracing::info!(space = %intent.space, audience = %intent.audience, reason, "retiring Space notification");
            txn.delete(self.key);
            return Ok(None);
        }
        Ok(Some(intent))
    }
}

async fn stale_reason(txn: &Txn<'_>, intent: &Intent, now: u64) -> Result<Option<&'static str>, SpaceError> {
    let Notification::Syncer {
        update, credential_jti, ..
    } = &intent.notification
    else {
        return Ok(None);
    };
    let current = match info_txn(txn, &intent.space).await {
        Ok(current) => current,
        Err(SpaceError::NotFound) => return Ok(Some("Space no longer exists")),
        Err(error) => return Err(error),
    };
    if current.generation != intent.generation {
        return Ok(Some("Space was recreated"));
    }
    if matches!(update, SpaceUpdate::Deleted) {
        return Ok((!current.deleted).then_some("Space is live"));
    }
    if current.deleted {
        return Ok(Some("Space was deleted"));
    }
    let Some(row) = registration(txn, &intent.space, &intent.audience).await? else {
        return Ok(Some("registration was withdrawn"));
    };
    if row.generation != intent.generation || intent.endpoint.as_deref() != Some(row.endpoint.as_str()) {
        return Ok(Some("registration changed"));
    }
    if let SpaceUpdate::RepoWrite { repo, .. } = update
        && !access_txn(txn, &intent.space, Some(repo)).await?.write
    {
        return Ok(Some("writer is no longer authorized"));
    }
    let lapsed = row.expires.saturating_mul(1000) <= now;
    match update {
        SpaceUpdate::RegistrationExpired { .. } if !lapsed || row.credential_jti != *credential_jti => {
            Ok(Some("registration was renewed"))
        }
        SpaceUpdate::RepoWrite { .. } | SpaceUpdate::RepoRemoved { .. } if lapsed => Ok(Some("registration expired")),
        _ => Ok(None),
    }
}

/// A failed expiry notice can withdraw only the authorization it was queued for.
async fn retire_expiry_notice(txn: &mut Txn<'_>, intent: &Intent) -> Result<(), SpaceError> {
    if let Notification::Syncer {
        credential_jti,
        update: SpaceUpdate::RegistrationExpired { .. },
        ..
    } = &intent.notification
    {
        withdraw_revoked(txn, &intent.space, &intent.audience, credential_jti).await?;
    }
    Ok(())
}

enum Delivery {
    Delivered,
    Retry(String),
    Terminal(String),
}

async fn deliver(
    reader: &Reader,
    fetcher: &Fetcher,
    resolver: &dyn IdentityResolver,
    intent: &Intent,
) -> Result<Delivery, SpaceError> {
    let repo_host;
    let endpoint = if let Some(endpoint) = &intent.endpoint {
        endpoint
    } else {
        repo_host = match resolve_repo_host(resolver, &intent.audience).await {
            Ok(endpoint) => endpoint,
            Err(error) => return Ok(Delivery::Retry(format!("repo host resolution: {error}"))),
        };
        &repo_host
    };
    let Ok(url) = callback_url(fetcher, endpoint, intent.notification.method()) else {
        return Ok(Delivery::Terminal("notification endpoint refused".into()));
    };
    let request = fetcher.client().post(url);
    let request = if matches!(intent.notification, Notification::Revoked { .. }) {
        let authority = Did::new(&intent.space.space_did);
        let Some(key) = reader.key(&authority, Purpose::Signing).await? else {
            return Ok(Delivery::Terminal("authority signing key no longer exists".into()));
        };
        let token = atproto_xrpcs::service_auth::mint_service_auth(
            &key,
            &intent.space.space_did,
            &intent.audience,
            intent.notification.method(),
            Duration::from_secs(60),
        )
        .map_err(|error| SpaceError::Invalid(format!("cannot sign notification: {error}")))?;
        request.bearer_auth(token)
    } else {
        request
    };
    if intent.deadline_ms <= now_ms()? {
        return Ok(Delivery::Terminal(
            "notification deadline expired during resolution".into(),
        ));
    }
    let response = request
        .header("content-type", "application/json")
        .body(intent.notification.body(&intent.space)?)
        .send()
        .await;
    Ok(match response {
        Ok(response) if response.status().is_success() => Delivery::Delivered,
        Ok(response) if retryable_status(response.status().as_u16()) => {
            Delivery::Retry(format!("HTTP {}", response.status()))
        }
        Ok(response) => Delivery::Terminal(format!("HTTP {}", response.status())),
        Err(error) => Delivery::Retry(format!("transport: {}", error.without_url())),
    })
}

const fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429) || (status >= 500 && status <= 599 && status != 501)
}

/// The alpha's backoff: one minute doubling to twelve hours, then 50–100% jitter.
fn retry_delay_ms(attempts: u32) -> Result<u64, SpaceError> {
    let base = 60_000_u64
        .saturating_mul(1_u64 << attempts.saturating_sub(1).min(16))
        .min(12 * 60 * 60 * 1000);
    let mut entropy = [0; 8];
    getrandom::fill(&mut entropy)
        .map_err(|error| SpaceError::Invalid(format!("retry jitter entropy unavailable: {error}")))?;
    Ok(base / 2 + u64::from_le_bytes(entropy) % (base / 2 + 1))
}

struct Finish {
    key: Vec<u8>,
    intent: Intent,
    result: Delivery,
    now_ms: u64,
}

impl Op for Finish {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let Some(value) = txn.get(&self.key).await? else {
            return Ok(());
        };
        let current: Intent = decode(&value)?;
        if current.id != self.intent.id || current.attempts != self.intent.attempts {
            return Ok(());
        }
        txn.delete(self.key);
        match self.result {
            Delivery::Delivered => {}
            Delivery::Terminal(reason) => {
                retire_expiry_notice(txn, &current).await?;
                tracing::warn!(space = %current.space, audience = %current.audience, reason, "Space notification refused permanently");
            }
            Delivery::Retry(reason) => {
                if current.deadline_ms <= self.now_ms {
                    retire_expiry_notice(txn, &current).await?;
                    return Ok(());
                }
                if stale_reason(txn, &current, self.now_ms).await?.is_some() {
                    tracing::info!(space = %current.space, audience = %current.audience, reason, "Space notification retired after retry deadline or generation change");
                    return Ok(());
                }
                let mut next = current;
                next.attempts = next.attempts.saturating_add(1);
                next.due_ms = self
                    .now_ms
                    .saturating_add(retry_delay_ms(next.attempts)?)
                    .min(next.deadline_ms);
                tracing::debug!(space = %next.space, audience = %next.audience, reason, attempts = next.attempts, "retrying Space notification later");
                enqueue(txn, &next)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "notify_tests.rs"]
mod tests;
