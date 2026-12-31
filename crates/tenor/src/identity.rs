//! Owner-signed World identities.
//!
//! The writer reserves keys and records intent; PLC requests run outside it.
//! An accepted creation intent keeps its keys until it becomes a World,
//! even if the client disappears during submission.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use atproto_identity::errors::PLCDIDError;
use atproto_identity::key::{KeyType, identify_key};
use atproto_identity::model::Document;
use atproto_identity::plc::{self, Operation, PlcState, UnsignedOperation};
use atproto_identity::validation::is_valid_handle;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use motet_net::Fetcher;
use motet_rules::Did;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::authorization::ServiceToken;
use crate::deletion;
use crate::keys::{KeyError, Purpose};
use crate::shard::{Handle, Op, SubmitError, Txn, TxnError};
use crate::store::{ReadError, Reader, keys};
use crate::world::{self, WorldInfo};

pub(crate) mod receipt;

const RESERVATION_SECONDS: u64 = 24 * 60 * 60;

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("invalid tenor public origin or handle domain")]
    Configuration,
    #[error("handle is invalid or outside the tenor's configured domains")]
    InvalidHandle,
    #[error("handle is already in use or reserved")]
    HandleTaken,
    #[error("operation ID is invalid or was reused for a different reservation")]
    InvalidReserveOp,
    #[error("World profile is invalid: {0}")]
    InvalidProfile(String),
    #[error("rotationKey must be a public P-256 or K-256 did:key")]
    InvalidRotationKey,
    #[error("reservation does not exist")]
    ReservationNotFound,
    #[error("reservation has expired")]
    ReservationExpired,
    #[error("only the reservation's owner may create its World")]
    NotOwner,
    #[error("signed operation differs from the reservation or lacks the owner's signature")]
    InvalidOperation,
    #[error("handle does not name an active World with a confirming DID document")]
    HandleNotFound,
    #[error("PLC document does not match the reserved genesis")]
    DocumentMismatch,
    #[error("identity state is inconsistent")]
    Inconsistent,
    #[error("the system clock is outside the supported range")]
    Clock,
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Plc(#[from] PLCDIDError),
    #[error(transparent)]
    Txn(#[from] TxnError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Submit(#[from] SubmitError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Repo(#[from] crate::repo::RepoError),
    #[error(transparent)]
    Space(#[from] crate::spaces::SpaceError),
    #[error("PLC operation could not be encoded: {0}")]
    Encoding(String),
}

/// Identity configuration shared by HTTP handlers and the reservation writer.
#[derive(Debug)]
pub struct Hosting {
    endpoint: String,
    service_did: String,
    audience: String,
    domains: Vec<String>,
    plc_directory: String,
    fetcher: Fetcher,
    relay_urls: Vec<Url>,
    hostname: String,
    members_world_writes: bool,
    operators: Vec<Did>,
    pub(crate) conversion: Option<Arc<crate::conversion_key::Credential>>,
}

impl Hosting {
    pub fn new(
        public_url: &Url,
        domains: Vec<String>,
        plc_directory: String,
        fetcher: Fetcher,
        relay_urls: Vec<Url>,
    ) -> Result<Self, IdentityError> {
        if !matches!(public_url.scheme(), "https" | "http")
            || public_url.host_str().is_none()
            || public_url.path() != "/"
            || !public_url.username().is_empty()
            || public_url.password().is_some()
            || public_url.query().is_some()
            || public_url.fragment().is_some()
        {
            return Err(IdentityError::Configuration);
        }
        let domains = domains
            .into_iter()
            .map(|domain| {
                if !domain.starts_with('.') || is_valid_handle(&format!("world{domain}")).is_none() {
                    return Err(IdentityError::Configuration);
                }
                Ok(domain.to_ascii_lowercase())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let hostname = public_url[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
        let service_did = format!("did:web:{}", hostname.replace(':', "%3A"));
        Ok(Self {
            endpoint: public_url.as_str().trim_end_matches('/').to_owned(),
            audience: format!("{service_did}#{}", crate::api::SERVICE_FRAGMENT),
            service_did,
            domains,
            plc_directory,
            fetcher,
            relay_urls,
            hostname,
            members_world_writes: false,
            operators: Vec::new(),
            conversion: None,
        })
    }

    /// Enable the experimental private creation and open procedures explicitly.
    #[must_use]
    pub fn with_members_world_writes(mut self, enabled: bool) -> Self {
        self.members_world_writes = enabled;
        self
    }

    /// Enable owner conversion only with the key shared with the serving AppView.
    #[must_use]
    pub fn with_conversion_key(mut self, key: [u8; 32]) -> Self {
        self.conversion = Some(Arc::new(crate::conversion_key::Credential::new(key)));
        self
    }

    /// Accounts that may delete any World on this tenor.
    #[must_use]
    pub fn with_operators(mut self, operators: Vec<Did>) -> Self {
        self.operators = operators;
        self
    }

    pub(crate) fn is_operator(&self, account: &Did) -> bool {
        self.operators.contains(account)
    }

    pub(crate) fn members_world_writes(&self) -> bool {
        self.members_world_writes
    }

    #[must_use]
    pub fn service_did(&self) -> &str {
        &self.service_did
    }

    #[must_use]
    pub fn audience(&self) -> &str {
        &self.audience
    }

    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    #[must_use]
    pub fn domains(&self) -> &[String] {
        &self.domains
    }

    /// The shared outbound client, including the tenor's network policy.
    #[must_use]
    pub fn fetcher(&self) -> &Fetcher {
        &self.fetcher
    }

    #[must_use]
    pub fn plc_directory(&self) -> &str {
        &self.plc_directory
    }

    fn handle(&self, handle: &str) -> Result<String, IdentityError> {
        let handle = normalize_handle(handle)?;
        if self.domains.iter().any(|domain| {
            handle
                .strip_suffix(domain)
                .is_some_and(|label| !label.is_empty() && !label.contains('.'))
        }) {
            Ok(handle)
        } else {
            Err(IdentityError::InvalidHandle)
        }
    }

    /// Relay failure cannot undo a durable World. Startup announces again.
    pub async fn announce(&self) {
        if let Err(error) = crate::crawl::announce(&self.fetcher, &self.relay_urls, &self.hostname).await {
            tracing::warn!(%error, "tenor crawl announcement failed");
        }
    }
}

/// Handle fields are bare DNS names, not at:// URIs or @-prefixed input.
fn normalize_handle(handle: &str) -> Result<String, IdentityError> {
    if handle.starts_with('@') || handle.contains('/') {
        return Err(IdentityError::InvalidHandle);
    }
    is_valid_handle(handle).ok_or(IdentityError::InvalidHandle)
}

/// The initial audience of a World's meta Space.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    #[default]
    Private,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReserveRequest {
    pub op: String,
    pub handle: String,
    pub rotation_key: String,
    pub tenor_rotation_key: bool,
    #[serde(default)]
    pub visibility: Visibility,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reserved {
    pub reservation: String,
    pub operation: UnsignedOperation,
    /// Base64url, without padding, of the canonical DAG-CBOR signing bytes.
    pub signing_bytes: String,
    /// Unix seconds. Creation must begin before this instant.
    pub expires_at: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRequest {
    pub reservation: String,
    pub signed_operation: Operation,
}

const MEMBERS_RESERVATION_V1: &[u8] = b"members-v1:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SceneRead {
    #[default]
    Public,
    MembersOnly,
}

/// Drafts expire; submitting intents and completed receipts do not. Keeping
/// the exact signed operation prevents a retry from deriving a second DID.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Reservation {
    #[serde(skip)]
    pub(crate) scene_read: SceneRead,
    pub(crate) owner: Did,
    #[serde(default)]
    pub(crate) request: Option<ReserveRequest>,
    pub(crate) handle: String,
    #[serde(default)]
    pub(crate) visibility: Visibility,
    #[serde(default)]
    pub(crate) name: Option<String>,
    pub(crate) operation: UnsignedOperation,
    pub(crate) expires: u64,
    pub(crate) signed: Option<Operation>,
    pub(crate) created: bool,
}

/// A reservation and its verified token share one shard transaction.
pub(crate) struct AuthorizedReserve {
    pub token: ServiceToken,
    pub request: ReserveRequest,
    pub scene_read: SceneRead,
    pub hosting: Arc<Hosting>,
    pub now: SystemTime,
}

impl Op for AuthorizedReserve {
    type Output = Reserved;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Reserved, IdentityError> {
        self.token.consume(txn).await?;
        ReserveWorld {
            owner: self.token.issuer,
            request: self.request,
            hosting: self.hosting,
            now: self.now,
        }
        .reserve(txn, self.scene_read)
        .await
    }
}

/// Reserves a handle and sealed keys on the one writer. The caller supplies
/// its clock instant so expiry is the same decision for the whole operation.
#[derive(Debug)]
pub struct ReserveWorld {
    pub owner: Did,
    pub request: ReserveRequest,
    pub hosting: Arc<Hosting>,
    pub now: SystemTime,
}

impl Op for ReserveWorld {
    type Output = Reserved;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Reserved, IdentityError> {
        self.reserve(txn, SceneRead::Public).await
    }
}

impl ReserveWorld {
    async fn reserve(self, txn: &mut Txn<'_>, scene_read: SceneRead) -> Result<Reserved, IdentityError> {
        if scene_read == SceneRead::MembersOnly && self.request.tenor_rotation_key {
            return Err(IdentityError::InvalidRotationKey);
        }
        let now = unix_seconds(self.now)?;
        atproto_record::record_key::check_record_key(&self.request.op).map_err(|_| IdentityError::InvalidReserveOp)?;
        let op_key = keys::reservation_op(&self.owner, &self.request.op);
        if let Some(id) = txn.get(&op_key).await? {
            let id = std::str::from_utf8(&id).map_err(|_| IdentityError::Inconsistent)?;
            let reserved = load(txn, id).await?;
            if reserved.scene_read != scene_read {
                return Err(IdentityError::InvalidReserveOp);
            }
            if reserved.signed.is_some() || reserved.expires > now {
                if reserved.request.as_ref() != Some(&self.request) {
                    return Err(IdentityError::InvalidReserveOp);
                }
                return reserved.receipt(id.to_owned());
            }
            remove_draft(txn, id, &reserved);
        }
        let handle = self.hosting.handle(&self.request.handle)?;
        let rotation = identify_key(&self.request.rotation_key).map_err(|_| IdentityError::InvalidRotationKey)?;
        if !self.request.rotation_key.starts_with("did:key:")
            || !matches!(rotation.key_type(), KeyType::P256Public | KeyType::K256Public)
        {
            return Err(IdentityError::InvalidRotationKey);
        }
        // An invalid profile must not strand a DID after PLC accepts genesis.
        let profile = serde_json::json!({
            "$type": "group.opensocial.profile",
            "displayName": self.request.name.as_deref().unwrap_or(&handle),
            "joinPolicy": "invite",
        });
        let profile = crate::repo::record_from_json(&profile)?;
        crate::repo::validate_record("group.opensocial.profile", "self", &profile).map_err(|error| match error {
            crate::repo::RepoError::InvalidRecord(message) => IdentityError::InvalidProfile(message),
            other => other.into(),
        })?;
        if deletion::handle_taken(txn, &handle, &self.owner).await? {
            return Err(IdentityError::HandleTaken);
        }
        if let Some(id) = txn.get(&keys::reserved_handle(&handle)).await? {
            let id = std::str::from_utf8(&id).map_err(|_| IdentityError::Inconsistent)?;
            let reserved = load(txn, id).await?;
            // A submitted genesis may already exist at PLC, even after a lost
            // response. Only unsigned drafts can safely be superseded.
            if reserved.signed.is_some()
                || (reserved.expires > now && (reserved.owner != self.owner || reserved.scene_read != scene_read))
            {
                return Err(IdentityError::HandleTaken);
            }
            remove_draft(txn, id, &reserved);
        }
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|_| KeyError::Random)?;
        let id = URL_SAFE_NO_PAD.encode(random);
        if txn.get(&keys::reservation(&id)).await?.is_some() {
            return Err(IdentityError::Inconsistent);
        }
        let signing = txn.generate_reserved_key(&id, Purpose::Signing)?;
        let kem = txn.generate_reserved_key(&id, Purpose::Kem)?;
        let tenor_rotation = self
            .request
            .tenor_rotation_key
            .then(|| txn.generate_reserved_key(&id, Purpose::Rotation))
            .transpose()?;
        let operation =
            crate::plc_genesis::prepare(&handle, &self.hosting.endpoint, rotation, signing, kem, tenor_rotation)?;
        let expires = now.checked_add(RESERVATION_SECONDS).ok_or(IdentityError::Clock)?;
        let reserved = Reservation {
            scene_read,
            owner: self.owner,
            handle,
            visibility: self.request.visibility,
            name: self.request.name.clone(),
            request: Some(self.request),
            operation,
            expires,
            signed: None,
            created: false,
        };
        reserved.save(txn, &id)?;
        txn.put(op_key, Bytes::copy_from_slice(id.as_bytes()));
        txn.put(
            keys::reserved_handle(&reserved.handle),
            Bytes::copy_from_slice(id.as_bytes()),
        );
        txn.put(reserved.expiry_key(&id), Bytes::copy_from_slice(id.as_bytes()));
        reserved.receipt(id)
    }
}

pub(crate) async fn load(txn: &Txn<'_>, id: &str) -> Result<Reservation, IdentityError> {
    let raw = txn
        .get(&keys::reservation(id))
        .await?
        .ok_or(IdentityError::ReservationNotFound)?;
    let (scene_read, json) = raw.strip_prefix(MEMBERS_RESERVATION_V1).map_or_else(
        || (SceneRead::Public, raw.as_ref()),
        |json| (SceneRead::MembersOnly, json),
    );
    let mut reserved: Reservation = serde_json::from_slice(json)?;
    reserved.scene_read = scene_read;
    Ok(reserved)
}

impl Reservation {
    fn receipt(self, id: String) -> Result<Reserved, IdentityError> {
        let signing_bytes = URL_SAFE_NO_PAD
            .encode(atproto_dasl::to_vec(&self.operation).map_err(|error| IdentityError::Encoding(error.to_string()))?);
        Ok(Reserved {
            reservation: id,
            operation: self.operation,
            signing_bytes,
            expires_at: self.expires,
        })
    }

    pub(crate) fn save(&self, txn: &mut Txn<'_>, id: &str) -> Result<(), IdentityError> {
        let value = match self.scene_read {
            SceneRead::Public => serde_json::to_vec(self)?,
            SceneRead::MembersOnly => {
                // Older binaries cannot deserialize a private draft as public.
                let mut value = MEMBERS_RESERVATION_V1.to_vec();
                serde_json::to_writer(&mut value, self)?;
                value
            }
        };
        txn.put(keys::reservation(id), value.into());
        Ok(())
    }

    fn expiry_key(&self, id: &str) -> Vec<u8> {
        match self.scene_read {
            SceneRead::Public => keys::reservation_expiry(id, self.expires),
            SceneRead::MembersOnly => keys::members_reservation_expiry(id, self.expires),
        }
    }
}

fn remove_draft(txn: &mut Txn<'_>, id: &str, reservation: &Reservation) {
    txn.delete(keys::reservation(id));
    txn.delete(keys::reserved_handle(&reservation.handle));
    txn.delete(reservation.expiry_key(id));
    if let Some(request) = &reservation.request {
        txn.delete(keys::reservation_op(&reservation.owner, &request.op));
    }
    for purpose in [Purpose::Signing, Purpose::Kem, Purpose::Rotation] {
        txn.delete(keys::reserved_key(id, purpose));
    }
}

/// Remove the reservation that became `world`. It names the owner and the World.
pub(crate) async fn forget_reservation(txn: &mut Txn<'_>, owner: &Did, world: &Did) -> Result<(), IdentityError> {
    for (_, id) in txn.scan(&keys::reservation_op(owner, ""), usize::MAX).await? {
        let id = std::str::from_utf8(&id).map_err(|_| IdentityError::Inconsistent)?;
        let reserved = load(txn, id).await?;
        if let Some(signed) = &reserved.signed
            && plc::Did::from_genesis(signed)?.to_string() == world.as_str()
        {
            remove_draft(txn, id, &reserved);
        }
    }
    Ok(())
}

/// Bounded expiry work, ordered oldest first so live drafts cannot starve
/// expired ones. A submitting intent has left this index before any network I/O.
#[derive(Debug)]
pub struct SweepReservations {
    pub now: SystemTime,
    /// Maximum records examined per index, so neither kind can starve the other.
    pub limit: usize,
}

#[derive(Debug, Default)]
pub struct ReservationSweep {
    pub removed: usize,
    pub quarantined_unreadable: usize,
    pub quarantined_inconsistent: usize,
    /// At least one index made progress through a full page.
    pub another_page: bool,
}

impl Op for SweepReservations {
    type Output = ReservationSweep;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<ReservationSweep, IdentityError> {
        let now = unix_seconds(self.now)?;
        let mut result = ReservationSweep::default();
        for prefix in [keys::RESERVATION_EXPIRIES, keys::MEMBERS_RESERVATION_EXPIRIES] {
            let mut processed = 0;
            for (key, value) in txn.scan(prefix, self.limit).await? {
                let id = std::str::from_utf8(&value).ok();
                let reservation = match id {
                    Some(id) => match load(txn, id).await {
                        Ok(reservation) => Some((id, reservation)),
                        Err(IdentityError::Json(_) | IdentityError::ReservationNotFound) => None,
                        Err(error) => return Err(error),
                    },
                    None => None,
                };
                match reservation {
                    Some((id, reservation)) if reservation.expiry_key(id) == key && reservation.signed.is_none() => {
                        if reservation.expires > now {
                            break;
                        }
                        remove_draft(txn, id, &reservation);
                        result.removed += 1;
                        processed += 1;
                        continue;
                    }
                    Some(_) => result.quarantined_inconsistent += 1,
                    None => result.quarantined_unreadable += 1,
                }
                // Preserve the draft and keys, but stop a bad index row blocking expiry.
                txn.put(keys::quarantined_reservation_expiry(&key), value);
                txn.delete(key.into());
                processed += 1;
            }
            result.another_page |= self.limit != 0 && processed == self.limit;
        }
        Ok(result)
    }
}

fn valid_reservation_id(id: &str) -> bool {
    id.len() == 43
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

struct BeginCreate {
    token: ServiceToken,
    request: CreateRequest,
    scene_read: SceneRead,
}

pub(crate) struct Created {
    pub info: WorldInfo,
    pub scene_read: SceneRead,
}

struct Prepared {
    id: String,
    did: Did,
    operation: Operation,
    created: bool,
    scene_read: SceneRead,
}

impl Op for BeginCreate {
    type Output = Prepared;
    type Error = IdentityError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Prepared, IdentityError> {
        self.token.consume(txn).await?;
        let id = self.request.reservation;
        if !valid_reservation_id(&id) {
            return Err(IdentityError::ReservationNotFound);
        }
        let mut reserved = load(txn, &id).await?;
        if reserved.owner != self.token.issuer {
            return Err(IdentityError::NotOwner);
        }
        if reserved.scene_read != self.scene_read {
            return Err(IdentityError::ReservationNotFound);
        }
        if reserved.signed.is_none() && reserved.expires <= unix_seconds(SystemTime::now())? {
            return Err(IdentityError::ReservationExpired);
        }
        verify_reserved(&reserved.operation, &self.request.signed_operation)?;
        let did = Did::new(plc::Did::from_genesis(&self.request.signed_operation)?.to_string());
        if reserved.scene_read == SceneRead::MembersOnly && !reserved.created {
            world::require_fresh_members_identity(txn, &did, &reserved.handle, &reserved.owner).await?;
            if txn.get(&keys::reserved_key(&id, Purpose::Rotation)).await?.is_some() {
                return Err(IdentityError::Inconsistent);
            }
        }
        if let Some(signed) = &reserved.signed {
            if signed != &self.request.signed_operation {
                return Err(IdentityError::InvalidOperation);
            }
        } else {
            reserved.signed = Some(self.request.signed_operation.clone());
            reserved.save(txn, &id)?;
            // From this point PLC may accept the operation even after a lost
            // response. Sweeping its keys would strand an irreversible DID.
            txn.delete(reserved.expiry_key(&id));
        }
        Ok(Prepared {
            id,
            did,
            operation: self.request.signed_operation,
            created: reserved.created,
            scene_read: reserved.scene_read,
        })
    }
}

fn verify_reserved(reserved: &UnsignedOperation, signed: &Operation) -> Result<(), IdentityError> {
    let (
        UnsignedOperation::PlcOperation {
            rotation_keys,
            verification_methods,
            also_known_as,
            services,
            prev,
        },
        Operation::PlcOperation {
            rotation_keys: signed_keys,
            verification_methods: signed_methods,
            also_known_as: signed_aliases,
            services: signed_services,
            prev: signed_prev,
            ..
        },
    ) = (reserved, signed)
    else {
        return Err(IdentityError::InvalidOperation);
    };
    if prev.is_some()
        || signed_prev.is_some()
        || rotation_keys != signed_keys
        || verification_methods != signed_methods
        || also_known_as != signed_aliases
        || services != signed_services
    {
        return Err(IdentityError::InvalidOperation);
    }
    let owner = rotation_keys.first().ok_or(IdentityError::Inconsistent)?;
    let owner = identify_key(owner).map_err(|_| IdentityError::Inconsistent)?;
    signed.verify(&[owner]).map_err(|_| IdentityError::InvalidOperation)
}

/// Publishes the exact owner-signed operation, then atomically creates the
/// World. A committed intent spends its token even if the PLC response fails;
/// retrying with a fresh token reconciles PLC before another submission.
pub(crate) async fn create(
    shard: &Handle,
    hosting: &Hosting,
    token: ServiceToken,
    request: CreateRequest,
    scene_read: SceneRead,
) -> Result<Created, IdentityError> {
    let prepared = shard
        .run(BeginCreate {
            token,
            request,
            scene_read,
        })
        .await??;
    if prepared.created {
        let info = world::get(shard.reader(), &prepared.did)
            .await?
            .ok_or(IdentityError::Inconsistent)?;
        return Ok(Created {
            info,
            scene_read: prepared.scene_read,
        });
    }
    let document = publish(hosting, &prepared.did, &prepared.operation).await?;
    let info = shard
        .run(world::CreateWorld {
            reservation: prepared.id,
            did: prepared.did,
            document,
            scene_read: prepared.scene_read,
        })
        .await??;
    hosting.announce().await;
    Ok(info)
}

async fn publish(hosting: &Hosting, did: &Did, operation: &Operation) -> Result<Document, IdentityError> {
    let mut expected = PlcState::new();
    operation.apply_to(&mut expected);
    // A previous request may have reached PLC but lost its response or died
    // before the local commit. Query first, including after a process restart.
    match plc::query(hosting.fetcher.client(), &hosting.plc_directory, did.as_str()).await {
        Ok(document) => return matching_document(did, &expected, document),
        Err(PLCDIDError::HttpRequestFailed { error, .. }) if error.status().is_some_and(|s| s.as_u16() == 404) => {}
        Err(error) => return Err(error.into()),
    }
    match plc::submit(
        hosting.fetcher.client(),
        &hosting.plc_directory,
        did.as_str(),
        operation,
    )
    .await
    {
        Ok(()) => Ok(expected.to_document(did.as_str())),
        Err(error) => {
            // Even a failed response can follow an accepted POST. Never mint
            // new keys or change the operation to recover from that ambiguity.
            if let Ok(document) = plc::query(hosting.fetcher.client(), &hosting.plc_directory, did.as_str()).await {
                return matching_document(did, &expected, document);
            }
            Err(error.into())
        }
    }
}

fn matching_document(did: &Did, expected: &PlcState, document: Document) -> Result<Document, IdentityError> {
    let actual = PlcState::from_document(&document).map_err(|_| IdentityError::DocumentMismatch)?;
    if document.id != did.as_str()
        || actual.verification_methods != expected.verification_methods
        || actual.services != expected.services
        || actual.also_known_as != expected.also_known_as
    {
        return Err(IdentityError::DocumentMismatch);
    }
    Ok(document)
}

/// Resolves only a hosted, active World whose DID document confirms the name.
pub async fn resolve_handle(reader: &Reader, handle: &str) -> Result<Did, IdentityError> {
    let handle = normalize_handle(handle)?;
    let raw = reader
        .get(&keys::handle(&handle))
        .await?
        .ok_or(IdentityError::HandleNotFound)?;
    let did = Did::new(std::str::from_utf8(&raw).map_err(|_| IdentityError::Inconsistent)?);
    let info = world::get(reader, &did).await?.ok_or(IdentityError::HandleNotFound)?;
    if info.status != world::Status::Active || info.handle != handle || !info.document.confirms_handle(&handle) {
        return Err(IdentityError::HandleNotFound);
    }
    Ok(did)
}

fn unix_seconds(now: SystemTime) -> Result<u64, IdentityError> {
    now.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| IdentityError::Clock)
}
