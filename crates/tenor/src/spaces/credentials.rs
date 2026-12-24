//! World-issued read credentials, single-use mint assertions, and per-JTI revocation.
//!
//! Adapted from atproto-pds `src/space/mint_authz.rs`, `src/http/space_auth.rs`,
//! `src/http/space_mac.rs`, `src/space/issued.rs`, and `src/space/revoke.rs` at 09a868cd (MIT).
//! Network verification precedes the shard operation. The operation rechecks
//! current access and records both replay identities and the issued credential.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::key::{
    KeyData, KeyType, SignaturePolicy, generate_key, identify_key, to_public, validate_with_policy,
};
use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_oauth::jwk::{WrappedJsonWebKey, WrappedJsonWebKeySet};
use atproto_space::credential::{
    CLOCK_SKEW_SECS, DelegationToken, SPACE_CREDENTIAL_MAX_AGE_SECS, SPACE_CREDENTIAL_TTL_SECS, SpaceCredential,
    create_space_credential, peek_delegation_token, space_host_audience, validate_cnf_kid, verify_delegation_token,
    verify_space_credential,
};
use atproto_space::http_signature::{self, SignedRequest};
use atproto_space::kem::{SharedSecret, decapsulate};
use atproto_space::mac::{ACCEPT_SIGNATURE_HEADER, MacProfile, MacRequest, parse_mac_request};
use atproto_space::types::SpaceUri;
use atproto_space_client::SpaceCredentialGrant;
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::Bytes;
use motet_net::Fetcher;
use motet_rules::Did;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

use super::{SpaceError, SpaceInfo, access, access_txn, decode, encode, info, info_txn, notify};
use crate::keys::Purpose;
use crate::shard::{Handle, Op, SubmitError, Txn};
use crate::store::{Reader, keys};

mod admission_fence;

pub(crate) use admission_fence::AdmissionFence;

const ATTESTATION_TYP: &str = "atproto-client-attestation+jwt";
const MAX_ATTESTATION_LIFETIME_SECS: u64 = 300;
/// Retain issued credentials across maximum lifetime and clock skew so revocations stay observable.
pub const REVOCATION_RETENTION_SECS: u64 = SPACE_CREDENTIAL_MAX_AGE_SECS + 2 * CLOCK_SKEW_SECS;

/// A protocol refusal is distinct from a storage failure.
#[derive(Debug, Error)]
pub enum CredentialError {
    #[error(transparent)]
    Space(#[from] SpaceError),
    #[error("Space not found")]
    SpaceNotFound,
    #[error("Space has been deleted")]
    SpaceDeleted,
    #[error("invalid credential key: {0}")]
    InvalidCredentialKey(String),
    #[error("invalid delegation token: {0}")]
    InvalidDelegationToken(String),
    #[error("invalid client attestation: {0}")]
    InvalidClientAttestation(String),
    #[error("could not verify client attestation: {0}")]
    AttestationUnavailable(String),
    #[error("the member cannot read this Space")]
    AccountNotAuthorized,
    #[error("the attested application is not allowed")]
    AppNotAuthorized,
    #[error("invalid credential: {0}")]
    InvalidToken(String),
    #[error("credential revoked")]
    CredentialRevoked,
    #[error("invalid credential-use signature: {0}")]
    BadSpaceSignature(String),
    #[error("the signed audience is not the requested account")]
    BadSpaceAudience,
    #[error("unusable Space MAC request: {0}")]
    InvalidSpaceMac(String),
    #[error("notification endpoint did not confirm registration")]
    RegistrationNotConfirmed,
    #[error("the hosted account has no usable KEM key")]
    KemKeyUnavailable,
}

impl CredentialError {
    /// The XRPC error name. HTTP decides the status for its method.
    #[must_use]
    pub fn error_name(&self) -> &'static str {
        match self {
            Self::SpaceNotFound | Self::Space(SpaceError::NotFound) => "SpaceNotFound",
            Self::SpaceDeleted | Self::Space(SpaceError::Deleted) => "SpaceDeleted",
            Self::InvalidCredentialKey(_) | Self::Space(SpaceError::Invalid(_)) => "InvalidRequest",
            Self::InvalidDelegationToken(_) => "InvalidDelegationToken",
            Self::InvalidClientAttestation(_) => "InvalidClientAttestation",
            Self::AttestationUnavailable(_) | Self::Space(SpaceError::NotAuthorized) => "NotAuthorized",
            Self::AccountNotAuthorized => "AccountNotAuthorized",
            Self::AppNotAuthorized => "AppNotAuthorized",
            Self::InvalidToken(_) => "InvalidToken",
            Self::CredentialRevoked => "CredentialRevoked",
            Self::BadSpaceSignature(_) => "BadSpaceSignature",
            Self::BadSpaceAudience => "BadSpaceAudience",
            Self::InvalidSpaceMac(_) => "InvalidSpaceMac",
            Self::RegistrationNotConfirmed => "RegistrationNotConfirmed",
            Self::KemKeyUnavailable => "KemKeyUnavailable",
            Self::Space(SpaceError::Conflict) => "InvalidSwap",
            Self::Space(_) => "InternalError",
        }
    }

    /// Preserve infrastructure failures when a transactional caller needs the core error type.
    #[must_use]
    pub fn into_space_error(self) -> SpaceError {
        match self {
            Self::Space(error) => error,
            Self::SpaceNotFound => SpaceError::NotFound,
            Self::SpaceDeleted => SpaceError::Deleted,
            Self::InvalidCredentialKey(reason)
            | Self::InvalidDelegationToken(reason)
            | Self::InvalidClientAttestation(reason)
            | Self::InvalidSpaceMac(reason) => SpaceError::Invalid(reason),
            Self::RegistrationNotConfirmed => SpaceError::Invalid(self.to_string()),
            Self::KemKeyUnavailable => SpaceError::Invalid("hosted account has no usable KEM key".into()),
            Self::AttestationUnavailable(_)
            | Self::AccountNotAuthorized
            | Self::AppNotAuthorized
            | Self::InvalidToken(_)
            | Self::CredentialRevoked
            | Self::BadSpaceSignature(_)
            | Self::BadSpaceAudience => SpaceError::NotAuthorized,
        }
    }
}

/// Untrusted input to `authorizeSpaceSync`. A DID in this input never authenticates a member.
pub struct MintRequest {
    pub space: SpaceUri,
    pub credential_key: String,
    pub delegation_token: Option<String>,
    pub client_attestation: Option<String>,
    pub notify: Option<notify::NotifyRequest>,
}

impl std::fmt::Debug for MintRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MintRequest")
            .field("space", &self.space)
            .field("credential_key", &self.credential_key)
            .field("delegation_token", &self.delegation_token.is_some())
            .field("client_attestation", &self.client_attestation.is_some())
            .field("notify", &self.notify.is_some())
            .finish()
    }
}

/// A network check cannot hold the shard writer. If skipped for a public
/// World, ensure the policy has not changed before using any grant.
#[derive(Clone, Copy, Debug)]
pub(super) enum Invitation {
    Disabled,
    PublicScenes,
    Direct,
}

impl Invitation {
    async fn recheck(self, txn: &Txn<'_>, space: &SpaceUri, via_world: bool) -> Result<(), CredentialError> {
        match self {
            Self::PublicScenes => super::require_public_scenes(txn, &Did::new(&space.space_did)).await?,
            Self::Direct if via_world => return Err(CredentialError::AccountNotAuthorized),
            Self::Direct | Self::Disabled => {}
        }
        Ok(())
    }
}

/// Verified assertions, not a cached access decision. Only `prepare_mint` can construct one.
#[derive(Debug)]
pub struct PreparedMint {
    pub(super) invitation: Invitation,
    space: SpaceUri,
    generation: String,
    credential_key: String,
    delegation: Option<DelegationToken>,
    attestation: Option<AttestationClaims>,
    notification: Option<notify::Subscription>,
}

impl PreparedMint {
    pub(super) fn issuer(&self) -> Option<&str> {
        self.delegation.as_ref().map(|token| token.iss.as_str())
    }
}

/// A credential and the authority's checkpoint at the same durable boundary.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedSync {
    pub credential: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_rev: Option<String>,
    #[serde(skip)]
    pub claims: SpaceCredential,
}

impl std::fmt::Debug for AuthorizedSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizedSync")
            .field("space_rev", &self.space_rev)
            .finish_non_exhaustive()
    }
}

/// The shard checks current access before a new callback and again after it.
/// A policy denial commits withdrawal; other errors leave the registration untouched.
pub async fn authorize_sync(
    handle: &Handle,
    fetcher: &Fetcher,
    prepared: PreparedMint,
) -> Result<Result<AuthorizedSync, CredentialError>, SubmitError> {
    let prepared = match handle
        .run(Authorize {
            prepared,
            confirmed: false,
        })
        .await?
    {
        Ok(MintOutcome::Confirm(prepared)) => *prepared,
        Ok(MintOutcome::Decided(result)) => return Ok(result),
        Err(error) => return Ok(Err(error)),
    };
    let Some(subscription) = &prepared.notification else {
        return Ok(Err(CredentialError::RegistrationNotConfirmed));
    };
    if !notify::confirm(fetcher, &prepared.space, subscription).await {
        return Ok(Err(CredentialError::RegistrationNotConfirmed));
    }
    let result = match handle
        .run(Authorize {
            prepared,
            confirmed: true,
        })
        .await?
    {
        Ok(MintOutcome::Decided(result)) => result,
        Ok(MintOutcome::Confirm(_)) => Err(CredentialError::RegistrationNotConfirmed),
        Err(error) => Err(error),
    };
    Ok(result)
}

struct Authorize {
    prepared: PreparedMint,
    confirmed: bool,
}

enum MintOutcome {
    Decided(Result<AuthorizedSync, CredentialError>),
    Confirm(Box<PreparedMint>),
}

impl Op for Authorize {
    type Output = MintOutcome;
    type Error = CredentialError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, Self::Error> {
        mint(txn, self.prepared, self.confirmed).await
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct DelegationOrigin {
    claims: DelegationToken,
    generation: String,
    member: String,
}

/// Bind a locally signed delegation to the member who requested it.
pub(super) async fn remember_delegation(
    txn: &mut Txn<'_>,
    world: &Did,
    member: &Did,
    space: &SpaceUri,
    generation: &str,
    token: &str,
) -> Result<(), SpaceError> {
    let claims = peek_delegation_token(token)?;
    if claims.iss != world.as_str() || claims.sub != space.to_string() {
        return Err(SpaceError::Invalid("delegation does not match its origin".into()));
    }
    let expiry = claims.exp.saturating_add(CLOCK_SKEW_SECS);
    let key = keys::space_delegation_origin(world, &claims.jti);
    if txn.get(&key).await?.is_some()
        || txn
            .get(&keys::space_delegation_replay(world.as_str(), &claims.jti))
            .await?
            .is_some()
    {
        return Err(SpaceError::Conflict);
    }
    txn.put(
        keys::space_delegation_expiry(expiry, world, &claims.jti),
        Bytes::copy_from_slice(&key),
    );
    txn.put(
        key,
        encode(&DelegationOrigin {
            claims,
            generation: generation.to_owned(),
            member: member.to_string(),
        })?,
    );
    Ok(())
}
/// Reclaim expired delegation bindings and their reverse entries in bounded batches.
#[derive(Debug)]
pub struct SweepDelegationOrigins {
    pub now: SystemTime,
    pub limit: usize,
}

impl Op for SweepDelegationOrigins {
    type Output = usize;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<usize, SpaceError> {
        let now = self
            .now
            .duration_since(UNIX_EPOCH)
            .map_err(|error| SpaceError::Invalid(error.to_string()))?
            .as_secs();
        if self.limit == 0 {
            return Ok(0);
        }
        let mut removed = 0;
        for (key, origin_key) in txn.scan(keys::SPACE_DELEGATION_EXPIRY, self.limit).await? {
            let expiry = expiry_timestamp(&key, keys::SPACE_DELEGATION_EXPIRY)?;
            if expiry > now {
                break;
            }
            if let Some(value) = txn.get(&origin_key).await? {
                let origin: DelegationOrigin = decode(&value)?;
                if origin.claims.exp.saturating_add(CLOCK_SKEW_SECS) != expiry {
                    return Err(SpaceError::Invalid(
                        "delegation expiry index disagrees with origin".into(),
                    ));
                }
                txn.delete(origin_key.to_vec());
            }
            txn.delete(key.to_vec());
            removed += 1;
        }
        let remaining = self.limit.saturating_sub(removed);
        if remaining > 0 {
            for (key, reverse_key) in txn.scan(keys::SPACE_DELEGATED_CREDENTIAL_EXPIRY, remaining).await? {
                if expiry_timestamp(&key, keys::SPACE_DELEGATED_CREDENTIAL_EXPIRY)? > now {
                    break;
                }
                txn.delete(reverse_key.to_vec());
                txn.delete(key.to_vec());
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// Reclaim expired issued credentials and spent mint-assertion replay rows in bounded batches.
#[derive(Debug)]
pub struct SweepCredentials {
    pub now: SystemTime,
    pub limit: usize,
}

impl Op for SweepCredentials {
    type Output = usize;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<usize, SpaceError> {
        let now = self
            .now
            .duration_since(UNIX_EPOCH)
            .map_err(|error| SpaceError::Invalid(error.to_string()))?
            .as_secs();
        if self.limit == 0 {
            return Ok(0);
        }
        let mut removed = 0;
        for (key, ledger_key) in txn.scan(keys::SPACE_CREDENTIAL_EXPIRY, self.limit).await? {
            let expiry = expiry_timestamp(&key, keys::SPACE_CREDENTIAL_EXPIRY)?;
            if expiry > now {
                break;
            }
            if let Some(value) = txn.get(&ledger_key).await? {
                let issued: IssuedCredential = decode(&value)?;
                if issued_expiry(&issued) != expiry {
                    return Err(SpaceError::Invalid(
                        "credential expiry index disagrees with ledger".into(),
                    ));
                }
                release_admission_fence(txn, &issued).await?;
                txn.delete(ledger_key.to_vec());
            }
            txn.delete(key.to_vec());
            removed += 1;
        }
        for prefix in [
            keys::SPACE_DELEGATION_REPLAY_EXPIRY,
            keys::SPACE_ATTESTATION_REPLAY_EXPIRY,
        ] {
            let remaining = self.limit.saturating_sub(removed);
            if remaining == 0 {
                break;
            }
            for (key, replay_key) in txn.scan(prefix, remaining).await? {
                let expiry = expiry_timestamp(&key, prefix)?;
                if expiry > now {
                    break;
                }
                if let Some(value) = txn.get(&replay_key).await? {
                    let exp: u64 = decode(&value)?;
                    if exp.saturating_add(CLOCK_SKEW_SECS) != expiry {
                        return Err(SpaceError::Invalid("replay expiry index disagrees with entry".into()));
                    }
                    txn.delete(replay_key.to_vec());
                }
                txn.delete(key.to_vec());
                removed += 1;
            }
        }
        Ok(removed)
    }
}

fn expiry_timestamp(key: &[u8], prefix: &[u8]) -> Result<u64, SpaceError> {
    let expiry: [u8; 8] = key
        .strip_prefix(prefix)
        .and_then(|suffix| suffix.get(..8))
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| SpaceError::Invalid("invalid expiry index".into()))?;
    Ok(u64::from_be_bytes(expiry))
}

/// The requesting member behind a locally hosted World's delegation.
#[derive(Debug, Serialize, Deserialize)]
pub struct CredentialOrigin {
    pub world: String,
    pub member: String,
}

/// Durable identity of one issued credential. Revocation never depends on another member's credential.
#[derive(Debug, Serialize, Deserialize)]
pub struct IssuedCredential {
    pub space: SpaceUri,
    pub generation: String,
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CredentialOrigin>,
    pub claims: SpaceCredential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) admission: Option<AdmissionRead>,
    pub revoked: bool,
}

/// The private key and compact credential are deliberately not persisted.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct AdmissionRead {
    pub(super) endpoint: String,
    pub(super) retire_at: u64,
    intent: [u8; 32],
    fence: AdmissionFence,
}

pub(crate) struct AdmissionGrant {
    pub(crate) grant: SpaceCredentialGrant,
    pub(crate) proof: AdmissionProof,
}

pub(crate) struct AdmissionProof {
    pub(crate) claims: SpaceCredential,
    generation: String,
    signing_key: String,
    retire_at: u64,
}

impl AdmissionProof {
    pub(crate) fn remaining(&self) -> Option<Duration> {
        let deadline = UNIX_EPOCH.checked_add(Duration::from_secs(self.retire_at))?;
        deadline
            .duration_since(SystemTime::now())
            .ok()
            .filter(|remaining| !remaining.is_zero())
    }
}

// The point read has a five-second timeout; retire the credential even if its
// request was dropped and the ordinary completion operation never runs.
const ADMISSION_RETIRE_SECS: u64 = 10;
const ADMISSION_TTL_SECS: u64 = 20;

pub(crate) async fn mint_admission(
    txn: &mut Txn<'_>,
    state: SpaceInfo,
    member: &Did,
    endpoint: String,
    intent: [u8; 32],
    fence: AdmissionFence,
) -> Result<Option<AdmissionGrant>, SpaceError> {
    if fence.is_busy(txn).await? {
        return Ok(None);
    }
    if state.deleted || !app_allowed(&state, None) || !access_txn(txn, &state.space, Some(member.as_str())).await?.read
    {
        return Err(SpaceError::NotAuthorized);
    }
    let signing = txn
        .key(&Did::new(&state.space.space_did), Purpose::Signing)
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    let signing_key = to_public(&signing).map_err(invalid_key)?.to_string();
    let binding = generate_key(KeyType::P256Private).map_err(invalid_key)?;
    let kid = to_public(&binding).map_err(invalid_key)?.to_string();
    let minted = create_space_credential(
        &state.space.space_did,
        &state.space,
        &kid,
        None,
        &signing,
        ADMISSION_TTL_SECS,
    )?;
    let grant = SpaceCredentialGrant::from_parts(minted.token, binding).map_err(invalid_key)?;
    let retire_at = grant.claims.iat.saturating_add(ADMISSION_RETIRE_SECS);
    let issued = IssuedCredential {
        space: state.space,
        generation: state.generation.clone(),
        member: Some(member.to_string()),
        origin: None,
        claims: minted.claims,
        registration: None,
        admission: Some(AdmissionRead {
            endpoint,
            retire_at,
            intent,
            fence,
        }),
        revoked: false,
    };
    let key = keys::space_credential(
        &issued.space.to_string(),
        &Did::new(&issued.space.space_did),
        &issued.claims.jti,
    );
    if txn.get(&key).await?.is_some() {
        return Err(SpaceError::Conflict);
    }
    let read = issued.admission.as_ref().ok_or(SpaceError::NotAuthorized)?;
    read.fence.claim(txn, &issued.claims.jti, read.retire_at)?;
    store_issued(txn, key, &issued)?;
    notify::schedule_admission_revocation(txn, &issued, false)?;
    Ok(Some(AdmissionGrant {
        grant,
        proof: AdmissionProof {
            claims: issued.claims,
            generation: state.generation,
            signing_key,
            retire_at,
        },
    }))
}

fn invalid_key(_: impl std::fmt::Display) -> SpaceError {
    SpaceError::Invalid("could not prepare an admission credential key".into())
}

async fn admission_row(
    txn: &Txn<'_>,
    space: &SpaceUri,
    jti: &str,
) -> Result<Option<(Vec<u8>, IssuedCredential)>, SpaceError> {
    let key = keys::space_credential(&space.to_string(), &Did::new(&space.space_did), jti);
    txn.get(&key).await?.map(|raw| Ok((key, decode(&raw)?))).transpose()
}

pub(crate) async fn recheck_admission(
    txn: &Txn<'_>,
    state: &SpaceInfo,
    member: &Did,
    proof: &AdmissionProof,
    intent: [u8; 32],
    fence: &AdmissionFence,
) -> Result<(), SpaceError> {
    let (_, issued) = admission_row(txn, &state.space, &proof.claims.jti)
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    let admission = issued.admission.as_ref().ok_or(SpaceError::NotAuthorized)?;
    check_issued(&issued, state, &proof.claims).map_err(CredentialError::into_space_error)?;
    if now_secs() >= admission.retire_at
        || admission.retire_at != proof.retire_at
        || admission.intent != intent
        || &admission.fence != fence
        || !fence.owns(txn, &issued.claims.jti).await?
        || proof.generation != state.generation
        || issued.member.as_deref() != Some(member.as_str())
        || notify::is_revoked_txn(txn, &state.space, &issued.claims.jti).await?
    {
        return Err(SpaceError::NotAuthorized);
    }
    let signing = txn
        .key(&Did::new(&state.space.space_did), Purpose::Signing)
        .await?
        .ok_or(SpaceError::NotAuthorized)?;
    if to_public(&signing).map_err(invalid_key)?.to_string() != proof.signing_key {
        return Err(SpaceError::NotAuthorized);
    }
    Ok(())
}

pub(crate) async fn retire_admission(txn: &mut Txn<'_>, space: &SpaceUri, jti: &str) -> Result<(), SpaceError> {
    let Some((key, mut issued)) = admission_row(txn, space, jti).await? else {
        return Ok(());
    };
    if issued.admission.is_some() && !issued.revoked {
        notify::schedule_admission_revocation(txn, &issued, true)?;
        release_admission_fence(txn, &issued).await?;
        issued.revoked = true;
        txn.put(key, encode(&issued)?);
    }
    Ok(())
}

// The scheduled notice is already due; do not enqueue it a second time.
pub(super) async fn mark_admission_revoked(txn: &mut Txn<'_>, space: &SpaceUri, jti: &str) -> Result<(), SpaceError> {
    let Some((key, mut issued)) = admission_row(txn, space, jti).await? else {
        return Ok(());
    };
    if issued.admission.is_some() && !issued.revoked {
        release_admission_fence(txn, &issued).await?;
        issued.revoked = true;
        txn.put(key, encode(&issued)?);
    }
    Ok(())
}

async fn release_admission_fence(txn: &mut Txn<'_>, issued: &IssuedCredential) -> Result<(), SpaceError> {
    if let Some(read) = &issued.admission {
        read.fence.release(txn, &issued.claims.jti).await?;
    }
    Ok(())
}

fn issued_expiry(issued: &IssuedCredential) -> u64 {
    issued.claims.exp.saturating_add(if issued.admission.is_some() {
        CLOCK_SKEW_SECS
    } else {
        REVOCATION_RETENTION_SECS
    })
}

fn store_issued(txn: &mut Txn<'_>, key: Vec<u8>, issued: &IssuedCredential) -> Result<(), SpaceError> {
    txn.put(
        keys::space_credential_expiry(issued_expiry(issued), &key),
        Bytes::copy_from_slice(&key),
    );
    txn.put(key, encode(issued)?);
    Ok(())
}

/// A signature-checked credential bound to one Space and one served account.
/// Mutation callers must use `recheck` inside their operation.
#[derive(Clone, Debug)]
pub struct VerifiedCredential {
    pub(super) invitation: Invitation,
    pub(super) member: Option<String>,
    space: SpaceUri,
    audience: Did,
    generation: String,
    claims: SpaceCredential,
}

impl VerifiedCredential {
    #[must_use]
    pub fn space(&self) -> &SpaceUri {
        &self.space
    }

    #[must_use]
    pub fn audience(&self) -> &Did {
        &self.audience
    }

    #[must_use]
    pub fn claims(&self) -> &SpaceCredential {
        &self.claims
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn app_allowed(state: &SpaceInfo, client: Option<&str>) -> bool {
    state
        .allowed_clients
        .as_ref()
        .is_none_or(|allowed| client.is_some_and(|client| allowed.iter().any(|candidate| candidate == client)))
}

/// Resolve and verify member/app assertions outside the shard writer.
/// Access and single-use assertions are checked again atomically by `mint`.
pub async fn prepare_mint(
    reader: &Reader,
    resolver: &dyn IdentityResolver,
    fetcher: &Fetcher,
    request: MintRequest,
) -> Result<PreparedMint, CredentialError> {
    validate_cnf_kid(&request.credential_key)
        .map_err(|error| CredentialError::InvalidCredentialKey(error.to_string()))?;
    let state = info(reader, &request.space).await?;
    if state.deleted {
        return Err(CredentialError::SpaceDeleted);
    }
    let token = request.delegation_token.as_deref().filter(|token| !token.is_empty());
    // Conceal a private Space before consulting its application policy or documents.
    if request.notify.is_none() && token.is_none() && !access(reader, &request.space, None).await?.read {
        return Err(CredentialError::SpaceNotFound);
    }
    let delegation = match token {
        Some(token) => {
            let unverified = peek_delegation_token(token)
                .map_err(|error| CredentialError::InvalidDelegationToken(error.to_string()))?;
            let key = member_key(reader, resolver, &unverified.iss).await?;
            Some(
                verify_delegation_token(token, &request.space.space_did, &request.space, &key)
                    .map_err(|error| CredentialError::InvalidDelegationToken(error.to_string()))?,
            )
        }
        None => None,
    };
    let attestation = match request.client_attestation.as_deref() {
        Some(token) => Some(verify_attestation(fetcher, token, &request.space).await?),
        None => None,
    };
    let notification = request
        .notify
        .map(|request| notify::validate(fetcher, request))
        .transpose()?;
    Ok(PreparedMint {
        invitation: Invitation::Disabled,
        space: request.space,
        generation: state.generation,
        credential_key: request.credential_key,
        delegation,
        attestation,
        notification,
    })
}

async fn member_key(
    reader: &Reader,
    resolver: &dyn IdentityResolver,
    member: &str,
) -> Result<KeyData, CredentialError> {
    let invalid = |reason: String| CredentialError::InvalidDelegationToken(reason);
    atproto_lexicon::validation::syntax::validate_did(member).map_err(|error| invalid(error.to_string()))?;
    if let Some(key) = reader
        .key(&Did::new(member), Purpose::Signing)
        .await
        .map_err(SpaceError::from)?
    {
        return to_public(&key).map_err(|error| invalid(error.to_string()));
    }
    let document = resolver
        .resolve(member)
        .await
        .map_err(|error| invalid(error.to_string()))?;
    if document.id != member {
        return Err(invalid("resolved DID document belongs to another account".into()));
    }
    let multibase = document
        .verification_method_multibase("atproto")
        .ok_or_else(|| invalid("DID document has no #atproto Multikey".into()))?;
    let key = identify_key(multibase).map_err(|error| invalid(error.to_string()))?;
    if !matches!(key.key_type(), KeyType::K256Public | KeyType::P256Public) {
        return Err(invalid("#atproto must be a public ES256 or ES256K key".into()));
    }
    Ok(key)
}

pub(super) async fn locally_hosted(txn: &Txn<'_>, world: &Did) -> Result<bool, SpaceError> {
    Ok(txn.get(&keys::world_info(world)).await?.is_some()
        || txn.get(&keys::sealed_key(world, Purpose::Signing)).await?.is_some())
}

async fn local_delegation_origin(
    txn: &Txn<'_>,
    prepared: &PreparedMint,
    generation: &str,
) -> Result<Option<(Vec<u8>, DelegationOrigin)>, CredentialError> {
    let Some(claims) = prepared.delegation.as_ref() else {
        return Ok(None);
    };
    let issuer = Did::new(&claims.iss);
    if !locally_hosted(txn, &issuer).await? {
        return Ok(None);
    }
    // A World signature alone cannot identify the member who requested it.
    let key = keys::space_delegation_origin(&issuer, &claims.jti);
    let origin: DelegationOrigin = txn
        .get(&key)
        .await
        .map_err(SpaceError::from)?
        .as_deref()
        .map(decode)
        .transpose()?
        .ok_or_else(|| CredentialError::InvalidDelegationToken("missing delegation origin".into()))?;
    if origin.claims != *claims {
        return Err(CredentialError::InvalidDelegationToken(
            "delegation does not match its origin".into(),
        ));
    }
    if origin.generation != generation {
        return Err(CredentialError::InvalidDelegationToken(
            "delegation belongs to an earlier Space generation".into(),
        ));
    }
    Ok(Some((key, origin)))
}

async fn check_mint_assertions(
    txn: &mut Txn<'_>,
    prepared: &PreparedMint,
    origin: Option<&(Vec<u8>, DelegationOrigin)>,
    spend: bool,
) -> Result<(), CredentialError> {
    let now = now_secs();
    if let Some(claims) = &prepared.delegation {
        let replay_expiry = claims.exp.saturating_add(CLOCK_SKEW_SECS);
        if replay_expiry <= now {
            return Err(CredentialError::InvalidDelegationToken(
                "token expired before mint".into(),
            ));
        }
        let replay_key = keys::space_delegation_replay(&claims.iss, &claims.jti);
        if txn.get(&replay_key).await.map_err(SpaceError::from)?.is_some() {
            return Err(CredentialError::InvalidDelegationToken("jti already used".into()));
        }
        if spend {
            txn.put(
                keys::space_delegation_replay_expiry(replay_expiry, &claims.iss, &claims.jti),
                Bytes::copy_from_slice(&replay_key),
            );
            txn.put(replay_key, encode(&claims.exp)?);
            if let Some((key, _)) = origin {
                txn.delete(key.clone());
                txn.delete(keys::space_delegation_expiry(
                    replay_expiry,
                    &Did::new(&claims.iss),
                    &claims.jti,
                ));
            }
        }
    }
    if let Some(claims) = &prepared.attestation {
        validate_attestation_claims(claims, &prepared.space, now)?;
        let replay_key = keys::space_attestation_replay(&claims.iss, &claims.jti);
        if txn.get(&replay_key).await.map_err(SpaceError::from)?.is_some() {
            return Err(CredentialError::InvalidClientAttestation(
                "issuer and jti already used".into(),
            ));
        }
        if spend {
            txn.put(
                keys::space_attestation_replay_expiry(
                    claims.exp.saturating_add(CLOCK_SKEW_SECS),
                    &claims.iss,
                    &claims.jti,
                ),
                Bytes::copy_from_slice(&replay_key),
            );
            txn.put(replay_key, encode(&claims.exp)?);
        }
    }
    Ok(())
}

/// Only definitive policy refusals withdraw a callback. Check replay before contacting a new endpoint.
async fn mint(txn: &mut Txn<'_>, prepared: PreparedMint, confirmed: bool) -> Result<MintOutcome, CredentialError> {
    let state = info_txn(txn, &prepared.space).await?;
    if state.deleted {
        return Err(CredentialError::SpaceDeleted);
    }
    if state.generation != prepared.generation {
        return Err(SpaceError::Conflict.into());
    }
    let origin = local_delegation_origin(txn, &prepared, &state.generation).await?;
    prepared
        .invitation
        .recheck(txn, &prepared.space, origin.is_some())
        .await?;
    let member = origin
        .as_ref()
        .map(|(_, origin)| {
            if origin.claims.iss == prepared.space.space_did {
                origin.member.as_str()
            } else {
                origin.claims.iss.as_str()
            }
        })
        .or_else(|| prepared.delegation.as_ref().map(|claims| claims.iss.as_str()));
    let client = prepared.attestation.as_ref().map(|claims| claims.iss.as_str());
    if let Some(denial) = mint_denial(txn, &state, member, origin.as_ref().map(|(_, origin)| origin), client).await? {
        if let Some(subscription) = &prepared.notification {
            check_mint_assertions(txn, &prepared, origin.as_ref(), false).await?;
            notify::withdraw(txn, &prepared.space, subscription);
        }
        return Ok(MintOutcome::Decided(Err(denial)));
    }
    let needs_confirmation = if let Some(subscription) = &prepared.notification {
        !confirmed && !notify::registered(txn, &prepared.space, &state.generation, subscription).await?
    } else {
        false
    };
    check_mint_assertions(txn, &prepared, origin.as_ref(), !needs_confirmation).await?;
    if needs_confirmation {
        return Ok(MintOutcome::Confirm(Box::new(prepared)));
    }
    let world = Did::new(&prepared.space.space_did);
    let key = txn
        .key(&world, Purpose::Signing)
        .await
        .map_err(SpaceError::from)?
        .ok_or(SpaceError::NotFound)?;
    let minted = create_space_credential(
        world.as_str(),
        &prepared.space,
        &prepared.credential_key,
        client,
        &key,
        SPACE_CREDENTIAL_TTL_SECS,
    )
    .map_err(SpaceError::from)?;
    let space_rev = notify::read_sequence(txn, &prepared.space, &state.generation).await?;
    let registration = prepared
        .notification
        .map(|subscription| notify::register(txn, &prepared.space, &state.generation, subscription, &minted.claims))
        .transpose()?;
    let ledger_key = keys::space_credential(&prepared.space.to_string(), &world, &minted.claims.jti);
    if txn.get(&ledger_key).await.map_err(SpaceError::from)?.is_some() {
        return Err(SpaceError::Conflict.into());
    }
    let member = member.map(str::to_owned);
    let origin = origin.map(|(_, origin)| CredentialOrigin {
        world: origin.claims.iss,
        member: origin.member,
    });
    if let Some(origin) = &origin {
        let world = Did::new(&origin.world);
        let reverse_key = keys::space_delegated_credential(&world, &ledger_key);
        txn.put(
            keys::space_delegated_credential_expiry(
                minted.claims.exp.saturating_add(CLOCK_SKEW_SECS),
                &world,
                &ledger_key,
            ),
            Bytes::copy_from_slice(&reverse_key),
        );
        txn.put(reverse_key, Bytes::copy_from_slice(&ledger_key));
    }
    let issued = IssuedCredential {
        space: prepared.space,
        generation: state.generation,
        member,
        origin,
        claims: minted.claims,
        registration,
        admission: None,
        revoked: false,
    };
    store_issued(txn, ledger_key, &issued)?;
    Ok(MintOutcome::Decided(Ok(AuthorizedSync {
        credential: minted.token,
        space_rev,
        claims: issued.claims,
    })))
}

async fn mint_denial(
    txn: &Txn<'_>,
    state: &SpaceInfo,
    member: Option<&str>,
    origin: Option<&DelegationOrigin>,
    client: Option<&str>,
) -> Result<Option<CredentialError>, SpaceError> {
    if !access_txn(txn, &state.space, member).await?.read {
        return Ok(Some(if member.is_none() {
            CredentialError::SpaceNotFound
        } else {
            CredentialError::AccountNotAuthorized
        }));
    }
    if let Some(origin) = origin
        && !crate::authorization::member_can_read_space(
            txn,
            &Did::new(&origin.claims.iss),
            &Did::new(&origin.member),
            &state.space,
        )
        .await?
    {
        return Ok(Some(CredentialError::AccountNotAuthorized));
    }
    Ok((!app_allowed(state, client)).then_some(CredentialError::AppNotAuthorized))
}

/// Read the durable status of this exact JTI, not an aggregate Space credential cache.
pub async fn issued(reader: &Reader, space: &SpaceUri, jti: &str) -> Result<Option<IssuedCredential>, SpaceError> {
    let key = keys::space_credential(&space.to_string(), &Did::new(&space.space_did), jti);
    reader.get(&key).await?.map(|value| decode(&value)).transpose()
}

async fn provenance_current(txn: &Txn<'_>, issued: &IssuedCredential) -> Result<bool, SpaceError> {
    if let Some(origin) = &issued.origin {
        return crate::authorization::member_can_read_space(
            txn,
            &Did::new(&origin.world),
            &Did::new(&origin.member),
            &issued.space,
        )
        .await;
    }
    let Some(member) = &issued.member else {
        return Ok(true);
    };
    // Old credentials naming a hosted World did not record the requesting member.
    Ok(member != &issued.space.space_did && !locally_hosted(txn, &Did::new(member)).await?)
}

async fn cached_provenance(
    txn: &Txn<'_>,
    issued: &IssuedCredential,
    cache: &mut BTreeMap<String, BTreeMap<String, bool>>,
) -> Result<bool, SpaceError> {
    let Some(origin) = &issued.origin else {
        return provenance_current(txn, issued).await;
    };
    if let Some(current) = cache.get(&origin.world).and_then(|members| members.get(&origin.member)) {
        return Ok(*current);
    }
    let current = provenance_current(txn, issued).await?;
    cache
        .entry(origin.world.clone())
        .or_default()
        .insert(origin.member.clone(), current);
    Ok(current)
}

async fn legacy_hosted_issuer(reader: &Reader, issued: &IssuedCredential) -> Result<bool, SpaceError> {
    if issued.origin.is_some() {
        return Ok(false);
    }
    let Some(member) = &issued.member else {
        return Ok(false);
    };
    let member = Did::new(member);
    Ok(member.as_str() == issued.space.space_did.as_str()
        || reader.get(&keys::world_info(&member)).await?.is_some()
        || reader
            .get(&keys::sealed_key(&member, Purpose::Signing))
            .await?
            .is_some())
}

/// Revoke every credential that its World would no longer issue, including secret Spaces.
/// Call after membership, role, access, app-policy or deletion changes, inside the same operation.
pub async fn reconcile(txn: &mut Txn<'_>, world: &Did) -> Result<(), SpaceError> {
    let own_prefix = keys::space_credentials(world);
    let mut rows = txn.scan(&own_prefix, usize::MAX).await?;
    let delegated = txn.scan(&keys::space_delegated_credentials(world), usize::MAX).await?;
    rows.reserve(delegated.len());
    for (_, key) in delegated {
        if !key.starts_with(&own_prefix)
            && let Some(value) = txn.get(&key).await?
        {
            rows.push((key, value));
        }
    }
    let mut cached_space: Option<(SpaceUri, Option<SpaceInfo>)> = None;
    let mut members = BTreeMap::<Option<String>, bool>::new();
    let mut origins = BTreeMap::<String, BTreeMap<String, bool>>::new();
    let now = now_secs();
    for (key, value) in rows {
        let mut issued: IssuedCredential = decode(&value)?;
        if issued.revoked {
            continue;
        }
        if cached_space.as_ref().is_none_or(|(space, _)| space != &issued.space) {
            let state = match info_txn(txn, &issued.space).await {
                Ok(state) => Some(state),
                Err(SpaceError::NotFound | SpaceError::Deleted) => None,
                Err(error) => return Err(error),
            };
            cached_space = Some((issued.space.clone(), state));
            members.clear();
            origins.clear();
        }
        let state = cached_space.as_ref().and_then(|(_, state)| state.as_ref());
        let active = state.is_some_and(|state| !state.deleted && state.generation == issued.generation);
        let app_ok = state.is_some_and(|state| app_allowed(state, issued.claims.client_id.as_deref()));
        let read = if active && app_ok {
            if let Some(read) = members.get(&issued.member) {
                *read
            } else {
                let read = access_txn(txn, &issued.space, issued.member.as_deref()).await?.read;
                // Cache once per member: many app credentials share the same access decision.
                members.insert(issued.member.clone(), read);
                read
            }
        } else {
            false
        };
        if read && cached_provenance(txn, &issued, &mut origins).await? {
            continue;
        }
        issued.revoked = true;
        release_admission_fence(txn, &issued).await?;
        if let Some(id) = &issued.registration {
            notify::withdraw_revoked(txn, &issued.space, id, &issued.claims.jti).await?;
        }
        if let Some(origin) = &issued.origin {
            let world = Did::new(&origin.world);
            txn.delete(keys::space_delegated_credential(&world, &key));
            txn.delete(keys::space_delegated_credential_expiry(
                issued.claims.exp.saturating_add(CLOCK_SKEW_SECS),
                &world,
                &key,
            ));
        }
        txn.put(key.to_vec(), encode(&issued)?);
        if issued.claims.exp.saturating_add(CLOCK_SKEW_SECS) > now {
            let expires = i64::try_from(issued.claims.exp)
                .map_err(|_| SpaceError::Invalid("credential expiry is outside Unix seconds range".into()))?;
            if issued.admission.is_some() {
                notify::schedule_admission_revocation(txn, &issued, true)?;
            } else {
                notify::queue_revocation(txn, &issued.space, &issued.claims.jti, expires).await?;
            }
        }
    }
    Ok(())
}

fn check_issued(issued: &IssuedCredential, state: &SpaceInfo, claims: &SpaceCredential) -> Result<(), CredentialError> {
    if issued.revoked || issued.generation != state.generation {
        return Err(CredentialError::CredentialRevoked);
    }
    if issued.claims != *claims || issued.space != state.space {
        return Err(CredentialError::InvalidToken(
            "claims do not match the issued JTI".into(),
        ));
    }
    if claims.exp.saturating_add(CLOCK_SKEW_SECS) <= now_secs() {
        return Err(CredentialError::InvalidToken("credential expired".into()));
    }
    if state.deleted {
        return Err(CredentialError::SpaceDeleted);
    }
    if !app_allowed(state, claims.client_id.as_deref()) {
        return Err(CredentialError::CredentialRevoked);
    }
    Ok(())
}

/// Recheck a previously authenticated request against the operation's overlay.
pub async fn recheck(txn: &Txn<'_>, verified: &VerifiedCredential) -> Result<(), CredentialError> {
    let (_, issued) = checked_issued(txn, verified).await?;
    verified
        .invitation
        .recheck(txn, &verified.space, issued.origin.is_some())
        .await?;
    if verified.member != issued.member {
        return Err(CredentialError::CredentialRevoked);
    }
    if !access_txn(txn, &verified.space, issued.member.as_deref()).await?.read {
        return Err(CredentialError::CredentialRevoked);
    }
    Ok(())
}

/// Recheck issuance and app policy without falling back to anonymous read.
/// The caller checks the explicit member grant in this same transaction.
pub(crate) async fn recheck_direct_app_reader(
    txn: &Txn<'_>,
    verified: &VerifiedCredential,
    reader: &Did,
) -> Result<Option<SpaceInfo>, CredentialError> {
    let (state, issued) = checked_issued(txn, verified).await?;
    Ok((issued.member.as_deref() == Some(reader.as_str())
        && issued.origin.is_none()
        && issued.claims.client_id.is_some())
    .then_some(state))
}

async fn checked_issued(
    txn: &Txn<'_>,
    verified: &VerifiedCredential,
) -> Result<(SpaceInfo, IssuedCredential), CredentialError> {
    let state = info_txn(txn, &verified.space).await?;
    if state.generation != verified.generation {
        return Err(CredentialError::CredentialRevoked);
    }
    let key = keys::space_credential(
        &verified.space.to_string(),
        &Did::new(&verified.space.space_did),
        &verified.claims.jti,
    );
    let row = txn
        .get(&key)
        .await
        .map_err(SpaceError::from)?
        .ok_or_else(|| CredentialError::InvalidToken("credential was not issued here".into()))?;
    let issued: IssuedCredential = decode(&row)?;
    check_issued(&issued, &state, &verified.claims)?;
    if issued.admission.is_some()
        || notify::is_revoked_txn(txn, &verified.space, &verified.claims.jti).await?
        || !provenance_current(txn, &issued).await?
    {
        return Err(CredentialError::CredentialRevoked);
    }
    Ok((state, issued))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, CredentialError> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .ok_or_else(|| CredentialError::BadSpaceSignature(format!("missing {name}")))?;
    if values.next().is_some() {
        return Err(CredentialError::BadSpaceSignature(format!("duplicate {name}")));
    }
    value
        .to_str()
        .map_err(|_| CredentialError::BadSpaceSignature(format!("invalid {name}")))
}

fn combined_header(headers: &HeaderMap, name: &str) -> Result<String, CredentialError> {
    let mut combined = String::new();
    for value in headers.get_all(name) {
        let value = value
            .to_str()
            .map_err(|_| CredentialError::BadSpaceSignature(format!("invalid {name}")))?;
        if value.trim().is_empty() {
            continue;
        }
        if !combined.is_empty() {
            combined.push_str(", ");
        }
        combined.push_str(value);
    }
    Ok(combined)
}

fn credential_token(headers: &HeaderMap) -> Result<&str, CredentialError> {
    let authorization = single_header(headers, "authorization")?;
    let (scheme, token) = authorization
        .split_once(' ')
        .ok_or_else(|| CredentialError::InvalidToken("missing credential scheme".into()))?;
    if !scheme.eq_ignore_ascii_case(http_signature::AUTH_SCHEME)
        || token.is_empty()
        || token.contains(char::is_whitespace)
    {
        return Err(CredentialError::InvalidToken(
            "expected Atproto-Space-Credential".into(),
        ));
    }
    Ok(token)
}

/// Authenticate the credential scheme before dispatch. The handler must still bind its requested Space/audience.
pub async fn authenticate_http(reader: &Reader, headers: &HeaderMap) -> Result<VerifiedCredential, CredentialError> {
    let token = credential_token(headers)?;
    let (_, payload, _) =
        compact_parts(token).ok_or_else(|| CredentialError::InvalidToken("not a compact JWS".into()))?;
    let unverified: SpaceCredential = decode_part(payload).map_err(CredentialError::InvalidToken)?;
    let space = unverified
        .sub
        .parse::<SpaceUri>()
        .map_err(|error| CredentialError::InvalidToken(error.to_string()))?;
    let audience = single_header(headers, http_signature::AUDIENCE_HEADER)?;
    verify_http(reader, headers, &space, &Did::new(audience)).await
}

/// Verify a locally issued credential and bind its HTTP Message Signature to the expected DID.
/// The repo read checks whether this host serves that DID after authenticating the request.
pub async fn verify_http(
    reader: &Reader,
    headers: &HeaderMap,
    space: &SpaceUri,
    audience: &Did,
) -> Result<VerifiedCredential, CredentialError> {
    let signed_audience = single_header(headers, http_signature::AUDIENCE_HEADER)?;
    if signed_audience != audience.as_str()
        || atproto_lexicon::validation::syntax::validate_did(signed_audience).is_err()
    {
        return Err(CredentialError::BadSpaceAudience);
    }
    let world = Did::new(&space.space_did);
    let signing = reader
        .key(&world, Purpose::Signing)
        .await
        .map_err(SpaceError::from)?
        .ok_or(CredentialError::SpaceNotFound)?;
    let public = to_public(&signing).map_err(|error| CredentialError::InvalidToken(error.to_string()))?;
    let claims = verify_space_credential(credential_token(headers)?, world.as_str(), space, &public)
        .map_err(|error| CredentialError::InvalidToken(error.to_string()))?;
    let signature_input = combined_header(headers, http_signature::SIGNATURE_INPUT_HEADER)?;
    let signature = combined_header(headers, http_signature::SIGNATURE_HEADER)?;
    http_signature::verify_credential_use(
        &SignedRequest {
            authorization: single_header(headers, "authorization")?,
            audience: signed_audience,
            signature_input: &signature_input,
            signature: &signature,
        },
        &claims.cnf.kid,
    )
    .map_err(|error| CredentialError::BadSpaceSignature(error.to_string()))?;
    let state = info(reader, space).await?;
    let issued = issued(reader, space, &claims.jti)
        .await?
        .ok_or_else(|| CredentialError::InvalidToken("credential was not issued here".into()))?;
    check_issued(&issued, &state, &claims)?;
    if issued.admission.is_some()
        || notify::is_revoked(reader, space, &claims.jti).await?
        || legacy_hosted_issuer(reader, &issued).await?
        || !access(reader, space, issued.member.as_deref()).await?.read
    {
        return Err(CredentialError::CredentialRevoked);
    }
    Ok(VerifiedCredential {
        invitation: Invitation::Disabled,
        member: issued.member,
        space: space.clone(),
        audience: audience.clone(),
        generation: state.generation,
        claims,
    })
}

/// Derive the required response MAC secret after credential authentication, before reading data.
///
/// The KEM key belongs to the signed audience, never implicitly to the Space authority.
/// Callers MAC the response and set `Vary: Accept-Signature`, including on errors.
pub async fn response_secret(
    txn: &Txn<'_>,
    headers: &HeaderMap,
    credential: &VerifiedCredential,
    profile: MacProfile,
) -> Result<(MacRequest, SharedSecret), CredentialError> {
    let header = combined_header(headers, ACCEPT_SIGNATURE_HEADER)
        .map_err(|error| CredentialError::InvalidSpaceMac(error.to_string()))?;
    let request = parse_mac_request((!header.is_empty()).then_some(header.as_str()), profile)
        .map_err(|error| CredentialError::InvalidSpaceMac(error.to_string()))?
        .ok_or_else(|| CredentialError::InvalidSpaceMac(format!("missing {} MAC request", profile.tag())))?;
    let key = txn
        .key(credential.audience(), Purpose::Kem)
        .await
        .map_err(SpaceError::from)?
        .ok_or(CredentialError::KemKeyUnavailable)?;
    if *key.key_type() != KeyType::P256Private {
        return Err(CredentialError::KemKeyUnavailable);
    }
    let secret =
        decapsulate(&key, &request.key_share).map_err(|error| CredentialError::InvalidSpaceMac(error.to_string()))?;
    Ok((request, secret))
}

#[derive(Deserialize)]
struct AttestationHeader {
    typ: String,
    alg: String,
    kid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AttestationClaims {
    iss: String,
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
    jti: String,
}

#[derive(Deserialize)]
struct ClientMetadata {
    jwks: Option<WrappedJsonWebKeySet>,
    jwks_uri: Option<String>,
}

fn compact_parts(token: &str) -> Option<(&str, &str, &str)> {
    let (input, signature) = token.rsplit_once('.')?;
    let (header, payload) = input.split_once('.')?;
    (!header.is_empty() && !payload.is_empty() && !signature.is_empty() && !payload.contains('.'))
        .then_some((header, payload, signature))
}

fn decode_part<T: DeserializeOwned>(encoded: &str) -> Result<T, String> {
    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn validate_attestation_claims(claims: &AttestationClaims, space: &SpaceUri, now: u64) -> Result<(), CredentialError> {
    let invalid = |reason: &str| CredentialError::InvalidClientAttestation(reason.into());
    if claims.iss != claims.sub {
        return Err(invalid("iss does not equal sub"));
    }
    if claims.aud != space_host_audience(&space.space_did) {
        return Err(invalid("aud must name the World's #atproto_pds service"));
    }
    if claims.iat > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(invalid("iat is in the future"));
    }
    if claims.exp <= now || claims.exp <= claims.iat || claims.exp - claims.iat > MAX_ATTESTATION_LIFETIME_SECS {
        return Err(invalid("attestation expired or exceeds the five-minute lifetime"));
    }
    if claims.jti.is_empty() {
        return Err(invalid("jti is empty"));
    }
    Ok(())
}

async fn client_document<T: DeserializeOwned>(fetcher: &Fetcher, url: &str) -> Result<T, CredentialError> {
    validate_service_endpoint(url)
        .map_err(|error| CredentialError::InvalidClientAttestation(format!("unusable client document URL: {error}")))?;
    let response = fetcher
        .get(url)
        .await
        .map_err(|error| CredentialError::AttestationUnavailable(error.to_string()))?;
    if !response.status.is_success() {
        let reason = format!("client document answered {}", response.status);
        return Err(
            if response.status.is_server_error() || response.status.as_u16() == 429 {
                CredentialError::AttestationUnavailable(reason)
            } else {
                CredentialError::InvalidClientAttestation(reason)
            },
        );
    }
    serde_json::from_slice(&response.body).map_err(|error| CredentialError::InvalidClientAttestation(error.to_string()))
}

fn attestation_key(header: &AttestationHeader, jwks: &WrappedJsonWebKeySet) -> Result<KeyData, CredentialError> {
    let invalid = |reason: &str| CredentialError::InvalidClientAttestation(reason.into());
    let key: &WrappedJsonWebKey = if let Some(kid) = header.kid.as_deref() {
        let mut matches = jwks.keys.iter().filter(|key| key.kid.as_deref() == Some(kid));
        let key = matches.next().ok_or_else(|| invalid("no JWK matches kid"))?;
        if matches.next().is_some() {
            return Err(invalid("JWKS contains duplicate kid"));
        }
        key
    } else {
        match jwks.keys.as_slice() {
            [key] => key,
            _ => return Err(invalid("an attestation without kid requires exactly one JWK")),
        }
    };
    if key.alg.as_deref().is_some_and(|alg| alg != header.alg)
        || key._use.as_deref().is_some_and(|usage| usage != "sig")
    {
        return Err(invalid("JWK is not for this signature algorithm"));
    }
    let public =
        KeyData::try_from(key).map_err(|error| CredentialError::InvalidClientAttestation(error.to_string()))?;
    let algorithm = match public.key_type() {
        KeyType::P256Public => "ES256",
        KeyType::K256Public => "ES256K",
        _ => return Err(invalid("JWKS must contain a public ES256 or ES256K key")),
    };
    if header.alg != algorithm {
        return Err(invalid("JWT alg does not match the verifying key"));
    }
    Ok(public)
}

fn verify_attestation_signature(
    token: &str,
    signature: &str,
    header: &AttestationHeader,
    jwks: &WrappedJsonWebKeySet,
) -> Result<(), CredentialError> {
    let invalid = |reason: String| CredentialError::InvalidClientAttestation(reason);
    let key = attestation_key(header, jwks)?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|error| invalid(error.to_string()))?;
    let (signing_input, _) = token
        .rsplit_once('.')
        .ok_or_else(|| invalid("not a compact JWS".into()))?;
    validate_with_policy(&key, &signature, signing_input.as_bytes(), SignaturePolicy::AnyS)
        .map_err(|error| invalid(error.to_string()))
}

async fn verify_attestation(
    fetcher: &Fetcher,
    token: &str,
    space: &SpaceUri,
) -> Result<AttestationClaims, CredentialError> {
    let invalid = |reason: String| CredentialError::InvalidClientAttestation(reason);
    let (header, payload, signature) = compact_parts(token).ok_or_else(|| invalid("not a compact JWS".into()))?;
    let header: AttestationHeader = decode_part(header).map_err(invalid)?;
    if header.typ != ATTESTATION_TYP {
        return Err(invalid("typ must be atproto-client-attestation+jwt".into()));
    }
    let claims: AttestationClaims = decode_part(payload).map_err(invalid)?;
    validate_attestation_claims(&claims, space, now_secs())?;
    let metadata: ClientMetadata = client_document(fetcher, &claims.iss).await?;
    let jwks = match (metadata.jwks, metadata.jwks_uri) {
        (Some(jwks), _) => jwks,
        (None, Some(uri)) => client_document(fetcher, &uri).await?,
        (None, None) => return Err(invalid("client metadata has neither jwks nor jwks_uri".into())),
    };
    verify_attestation_signature(token, signature, &header, &jwks)?;
    Ok(claims)
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
