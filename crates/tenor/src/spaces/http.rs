//! Registered World Space methods and their bound-credential boundary.
//!
//! Wire shapes, pagination and MAC ordering follow atproto-pds
//! `http/space_handlers.rs`, `space/reader.rs` and `http/space_mac.rs` at
//! 4a8b9a4a (MIT). Storage, authorization and mutations use Motet's shard.
//!
//! `listRecords` applies one limit across ascending collections. Whole-Space
//! cursors join the last collection and rkey with U+0001. A collection alone
//! resumes at its start.
//! Revocation notifications carry credential JTIs in the `credentials` array.

use std::sync::Arc;

use atproto_identity::traits::IdentityResolver;
use atproto_lexicon::validation::syntax::{validate_did, validate_nsid, validate_record_key, validate_tid};
use atproto_oauth::scopes::{SpaceAction, SpaceManageVerb};
use atproto_record::tid::Tid;
use atproto_space::commit::{Commit, CommitContext, create_commit};
use atproto_space::credential::{DELEGATION_TOKEN_TTL_SECS, create_delegation_token};
use atproto_space::kem::SharedSecret;
use atproto_space::mac::{
    ACCEPT_SIGNATURE_HEADER, COMMIT_HEADER, MacHeaders, MacProfile, MacRequest, RECORD_HEADER, SIGNATURE_HEADER,
    SIGNATURE_INPUT_HEADER, record_mac_headers,
};
use atproto_space::set_hash::{LtHash, SetHash};
use atproto_space::space_repo::OpAction;
use atproto_space::storage::{OplogCursor, RepoState, SpaceRepoStorage};
use atproto_space::sync::{RepoStarWriter, STAR_MEDIA_TYPE};
use atproto_space::types::SPACE_URI_PREFIX;
use atproto_space::{LexBytes, RecordUri, SpaceUri};
use axum::Json;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Request};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use motet_lexicons::Record;
use motet_lexicons::group_opensocial_access::Access as AccessRecord;
use motet_lexicons::group_opensocial_membership::Membership;
use motet_rules::Did;
use motet_xrpc::server::{Authenticate, Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::credentials::{self, CredentialError, VerifiedCredential};
use super::storage::TxnStorage;
use super::{SpaceError, SpaceWrite, notify};
use crate::authorization::{Actor, Policy, require_active_world};
use crate::invited::Players;
use crate::shard::{Handle, Op, Txn};
use crate::store::keys;

mod collection_page;
use collection_page::CollectionPage;

/// Shared by registered handlers; the identity resolver must use motet-net.
pub struct State {
    pub shard: Handle,
    pub resolver: Arc<dyn IdentityResolver>,
    pub fetcher: motet_net::Fetcher,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpaceHttpState")
            .field("shard", &self.shard)
            .finish_non_exhaustive()
    }
}

const fn query(nsid: &'static str, access: Access) -> Method {
    Method {
        nsid,
        kind: Kind::Query,
        access,
        max_body: 0,
    }
}

const fn procedure(nsid: &'static str, access: Access, max_body: usize) -> Method {
    Method {
        nsid,
        kind: Kind::Procedure,
        access,
        max_body,
    }
}

// The standard create/update and membership mutations are not declared: their
// imperative per-member ACL would compete with opensocial's role records.
// Group creation/deletion and conditional access/membership record writes
// remain the one management path; getSpace/listMembers derive their view.
const METHODS: &[Method] = &[
    procedure("com.atproto.space.authorizeSpaceSync", Access::Public, 64 * 1024),
    query("com.atproto.space.getDelegationToken", Access::Service),
    query("com.atproto.space.listWriters", Access::SpaceCredential),
    query("com.atproto.space.getRepo", Access::SpaceCredential),
    query("com.atproto.space.getLatestCommit", Access::SpaceCredential),
    query("com.atproto.space.listRepoOps", Access::SpaceCredential),
    query("com.atproto.space.getRecord", Access::SpaceCredential),
    query("com.atproto.space.listRecords", Access::SpaceCredential),
    query("com.atproto.space.getBlob", Access::SpaceCredential),
    query("com.atproto.space.listBlobs", Access::SpaceCredential),
    procedure(notify::NOTIFY_REPO_UPDATE_NSID, Access::Service, 4096),
    procedure(notify::NOTIFY_CREDENTIALS_REVOKED_NSID, Access::Service, 64 * 1024),
    procedure("com.atproto.space.createRecord", Access::Service, 2 * 1024 * 1024),
    procedure("com.atproto.space.putRecord", Access::Service, 2 * 1024 * 1024),
    procedure("com.atproto.space.deleteRecord", Access::Service, 4096),
    procedure("com.atproto.space.applyWrites", Access::Service, 4 * 1024 * 1024),
    query("com.atproto.space.listSpaces", Access::Service),
    procedure("group.opensocial.createSpace", Access::Service, 64 * 1024),
    procedure("group.opensocial.deleteSpace", Access::Service, 4096),
    procedure("com.atproto.space.deleteSpace", Access::Service, 4096),
    query("com.atproto.space.getSpace", Access::Service),
    query("com.atproto.memberspace.listMembers", Access::Service),
];

/// Adds every implemented Space method to the host's one fail-closed registry.
/// Each handler retains a shared reference to the borrowed state.
#[must_use]
pub fn register<S: Clone + Send + Sync + 'static>(service: Service<S>, state: &Arc<State>) -> Service<S> {
    routes(service, state, None)
}

pub(crate) fn register_invited<S: Clone + Send + Sync + 'static>(
    service: Service<S>,
    state: &Arc<State>,
    players: &Arc<Players>,
) -> Service<S> {
    routes(service, state, Some(players))
}

fn routes<S: Clone + Send + Sync + 'static>(
    mut service: Service<S>,
    state: &Arc<State>,
    players: Option<&Arc<Players>>,
) -> Service<S> {
    for method in METHODS {
        let state = Arc::clone(state);
        let nsid = method.nsid;
        let players = players.cloned();
        service = service.method(method.clone(), move |_, caller, input| {
            dispatch(Arc::clone(&state), nsid, caller, input, players.clone())
        });
    }
    service
}

/// Wraps the host authenticator. A malformed or forged Space proof never
/// falls through to anonymous, account, or service-auth admission.
#[must_use]
pub fn authenticate(next: Authenticate, state: Arc<State>) -> Authenticate {
    Arc::new(move |request| {
        let is_space = request.headers.get_all(header::AUTHORIZATION).iter().any(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.split_whitespace().next())
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case(atproto_space::http_signature::AUTH_SCHEME))
        });
        if !is_space {
            return next(request);
        }
        let state = Arc::clone(&state);
        Box::pin(async move {
            let verified = credentials::authenticate_http(state.shard.reader(), request.headers)
                .await
                .map_err(credential_error)?;
            Ok(Caller::SpaceCredential {
                space: verified.space().to_string(),
                audience: verified.audience().to_string(),
            })
        })
    })
}

/// Preserve credential-read headers even when a standalone Space router refuses a request.
pub async fn credential_read_headers(
    path: Result<Path<String>, PathRejection>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = next.run(request).await;
    if let Ok(Path(nsid)) = path {
        apply_read_headers(&nsid, false, response.headers_mut());
    }
    response
}

pub(crate) fn apply_read_headers(nsid: &str, private: bool, headers: &mut HeaderMap) {
    if private
        || METHODS
            .iter()
            .any(|method| method.nsid == nsid && matches!(method.access, Access::SpaceCredential))
    {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    if matches!(
        nsid,
        "com.atproto.space.getRepo"
            | "com.atproto.space.getLatestCommit"
            | "com.atproto.space.listRepoOps"
            | "com.atproto.space.getRecord"
    ) {
        headers.append(header::VARY, HeaderValue::from_static(ACCEPT_SIGNATURE_HEADER));
        for name in [COMMIT_HEADER, RECORD_HEADER, SIGNATURE_INPUT_HEADER, SIGNATURE_HEADER] {
            headers.append(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(name));
        }
    }
}

async fn dispatch(
    state: Arc<State>,
    nsid: &str,
    caller: Caller,
    input: Input,
    players: Option<Arc<Players>>,
) -> Result<Response, XrpcError> {
    let invited = players.is_some();
    let players = players.as_deref();
    match nsid {
        "com.atproto.space.authorizeSpaceSync" => authorize_sync(&state, &input, players).await,
        "com.atproto.space.getDelegationToken" => delegation(&state, caller, &input, invited).await,
        "com.atproto.space.listWriters" => list_writers(&state, &input, players).await,
        "com.atproto.space.getRepo"
        | "com.atproto.space.getLatestCommit"
        | "com.atproto.space.listRepoOps"
        | "com.atproto.space.getRecord"
        | "com.atproto.space.listRecords"
        | "com.atproto.space.getBlob"
        | "com.atproto.space.listBlobs" => read_repo(&state, nsid, input, players).await,
        notify::NOTIFY_REPO_UPDATE_NSID | notify::NOTIFY_CREDENTIALS_REVOKED_NSID => {
            receive_notify(&state, nsid, caller, &input).await
        }
        "com.atproto.space.createRecord"
        | "com.atproto.space.putRecord"
        | "com.atproto.space.deleteRecord"
        | "com.atproto.space.applyWrites" => write_records(&state, nsid, caller, &input, invited).await,
        "com.atproto.space.listSpaces" => list_spaces(&state, caller, &input, invited).await,
        "group.opensocial.createSpace" => create_space(&state, caller, &input, invited).await,
        "group.opensocial.deleteSpace" => delete_space(&state, caller, &input, DeleteMode::Group, invited).await,
        "com.atproto.space.deleteSpace" => delete_space(&state, caller, &input, DeleteMode::Standard, invited).await,
        "com.atproto.space.getSpace" => describe_space(&state, caller, &input, invited).await,
        "com.atproto.memberspace.listMembers" => list_members(&state, caller, &input, invited).await,
        _ => Err(XrpcError::MethodNotImplemented),
    }
}

fn protocol(status: StatusCode, name: &'static str, message: impl Into<String>) -> XrpcError {
    XrpcError::Protocol {
        status,
        name,
        message: message.into(),
    }
}

fn invalid(message: impl Into<String>) -> XrpcError {
    XrpcError::InvalidRequest(message.into())
}

fn internal(error: impl std::fmt::Display) -> XrpcError {
    tracing::error!(error = %error, "Space operation failed");
    XrpcError::Internal
}

fn credential_error(error: CredentialError) -> XrpcError {
    let name = error.error_name();
    let status = match name {
        "SpaceNotFound"
        | "SpaceDeleted"
        | "InvalidDelegationToken"
        | "InvalidClientAttestation"
        | "InvalidRequest"
        | "InvalidSpaceMac"
        | "RegistrationNotConfirmed"
        | "InvalidSwap" => StatusCode::BAD_REQUEST,
        "AccountNotAuthorized" | "AppNotAuthorized" | "NotAuthorized" => StatusCode::FORBIDDEN,
        "KemKeyUnavailable" => StatusCode::INTERNAL_SERVER_ERROR,
        "InternalError" | "InternalServerError" => return internal(error),
        _ => StatusCode::UNAUTHORIZED,
    };
    protocol(status, name, error.to_string())
}

fn space_error(error: SpaceError) -> XrpcError {
    match error {
        SpaceError::NotFound | SpaceError::Deleted => {
            protocol(StatusCode::BAD_REQUEST, "SpaceNotFound", "Space not found")
        }
        SpaceError::NotAuthorized => XrpcError::AuthRequired,
        SpaceError::Conflict => protocol(StatusCode::BAD_REQUEST, "InvalidSwap", "the expected record changed"),
        SpaceError::FutureRev => protocol(
            StatusCode::BAD_REQUEST,
            "FutureRev",
            "notification revision is too far in the future",
        ),
        SpaceError::ServiceNotResolvable(message) => protocol(StatusCode::BAD_REQUEST, "ServiceNotResolvable", message),
        SpaceError::Protocol(error) => protocol_error(error),
        SpaceError::Invalid(message)
        | SpaceError::Repo(
            crate::repo::RepoError::InvalidRecord(message) | crate::repo::RepoError::UnknownCollection(message),
        ) => invalid(message),
        other => internal(other),
    }
}

fn protocol_error(error: atproto_space::SpaceError) -> XrpcError {
    match error {
        atproto_space::SpaceError::Storage { .. } => internal(error),
        _ => invalid(error.to_string()),
    }
}

fn body<T: DeserializeOwned>(input: &Input) -> Result<T, XrpcError> {
    serde_json::from_slice(&input.body).map_err(|error| invalid(error.to_string()))
}

fn parameter<'a>(input: &'a Input, name: &str) -> Result<Option<&'a str>, XrpcError> {
    let mut values = input.params.iter().filter(|(key, _)| key == name);
    let value = values.next().map(|(_, value)| value.as_str());
    if values.next().is_some() {
        return Err(invalid(format!("duplicate {name}")));
    }
    Ok(value)
}

fn required<'a>(input: &'a Input, name: &str) -> Result<&'a str, XrpcError> {
    parameter(input, name)?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("missing {name}")))
}

fn page_limit(input: &Input, default: u32, maximum: u32) -> Result<u32, XrpcError> {
    parameter(input, "limit")?.map_or(Ok(default), |value| {
        value
            .parse::<u32>()
            .ok()
            .filter(|limit| (1..=maximum).contains(limit))
            .ok_or_else(|| invalid(format!("limit must be from 1 to {maximum}")))
    })
}

fn flag(input: &Input, name: &str) -> Result<bool, XrpcError> {
    parameter(input, name)?.map_or(Ok(false), |value| {
        value.parse().map_err(|_| invalid(format!("invalid {name}")))
    })
}

fn parse_space(value: &str) -> Result<SpaceUri, XrpcError> {
    value.parse().map_err(protocol_error)
}

fn parse_did(value: &str) -> Result<Did, XrpcError> {
    validate_did(value).map_err(|_| invalid("invalid repo DID"))?;
    Ok(Did::new(value))
}

fn invalid_cursor() -> XrpcError {
    protocol(StatusCode::BAD_REQUEST, "InvalidCursor", "malformed cursor")
}

fn oplog_cursor(input: &Input) -> Result<Option<OplogCursor>, XrpcError> {
    let cursor = parameter(input, "cursor")?
        .filter(|value| !value.is_empty())
        .map(|value| {
            let (rev, idx) = value.split_once('/').ok_or_else(invalid_cursor)?;
            validate_tid(rev).map_err(|_| invalid_cursor())?;
            Ok::<_, XrpcError>(OplogCursor::new(rev.into(), idx.parse().map_err(|_| invalid_cursor())?))
        })
        .transpose()?;
    let since = parameter(input, "since")?
        .filter(|value| !value.is_empty())
        .map(|value| {
            validate_tid(value).map_err(|_| invalid("since must be a valid TID"))?;
            Ok::<_, XrpcError>(OplogCursor::new(value.into(), u32::MAX))
        })
        .transpose()?;
    // Both filters apply; a bare since rules out every operation at that revision.
    Ok(cursor
        .into_iter()
        .chain(since)
        .max_by(|a, b| (&a.rev, a.idx).cmp(&(&b.rev, b.idx))))
}

async fn private_world(reader: &crate::store::Reader, space: &SpaceUri) -> Result<bool, XrpcError> {
    reader
        .get(&keys::members_only_scenes(&Did::new(&space.space_did)))
        .await
        .map(|policy| policy.is_some())
        .map_err(internal)
}

async fn verify(
    state: &State,
    input: &Input,
    space: &SpaceUri,
    audience: &Did,
    players: Option<&Players>,
) -> Result<VerifiedCredential, XrpcError> {
    let reader = state.shard.reader();
    let mut verified = credentials::verify_http(reader, &input.headers, space, audience)
        .await
        .map_err(credential_error)?;
    if let Some(players) = players {
        verified.invitation = if private_world(reader, space).await? {
            if let Some(member) = verified.member.as_deref() {
                players.check(member).await?;
            }
            credentials::Invitation::Direct
        } else {
            credentials::Invitation::PublicScenes
        };
    }
    Ok(verified)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthorizeInput {
    space: String,
    credential_key: String,
    delegation_token: Option<String>,
    client_attestation: Option<String>,
    notify: Option<notify::NotifyRequest>,
}

async fn authorize_sync(state: &State, input: &Input, players: Option<&Players>) -> Result<Response, XrpcError> {
    let input: AuthorizeInput = body(input)?;
    let space = parse_space(&input.space)?;
    let reader = state.shard.reader();
    let private = (players.is_some() || input.notify.is_some()) && private_world(reader, &space).await?;
    // A callback keeps receiving writer identities without a fresh player check.
    if private && input.notify.is_some() {
        return Err(credential_error(CredentialError::SpaceNotFound));
    }
    // Verify the endpoint on the very document that provides the issuer's key.
    let resolver: &dyn IdentityResolver = if let Some(players) = players
        && private
    {
        players
    } else {
        state.resolver.as_ref()
    };
    let mut prepared = credentials::prepare_mint(
        reader,
        resolver,
        &state.fetcher,
        credentials::MintRequest {
            space,
            credential_key: input.credential_key,
            notify: input.notify,
            delegation_token: input.delegation_token.filter(|value| !value.is_empty()),
            client_attestation: input.client_attestation.filter(|value| !value.is_empty()),
        },
    )
    .await
    .map_err(credential_error)?;
    if let Some(players) = players {
        prepared.invitation = if private {
            if let Some(issuer) = prepared.issuer() {
                players.active(issuer).await?;
            }
            credentials::Invitation::Direct
        } else {
            credentials::Invitation::PublicScenes
        };
    }
    let authorized = credentials::authorize_sync(&state.shard, &state.fetcher, prepared)
        .await
        .map_err(internal)?
        .map_err(credential_error)?;
    Ok(Json(authorized).into_response())
}

async fn list_writers(state: &State, input: &Input, players: Option<&Players>) -> Result<Response, XrpcError> {
    let space = parse_space(required(input, "space")?)?;
    let credential = verify(state, input, &space, &Did::new(&space.space_did), players).await?;
    let page = state
        .shard
        .run(ListWriters {
            space,
            credential,
            cursor: parameter(input, "cursor")?.map(str::to_owned),
            limit: page_limit(input, 100, 1000)? as usize,
        })
        .await
        .map_err(internal)??;
    Ok(Json(page).into_response())
}

struct ListWriters {
    space: SpaceUri,
    credential: VerifiedCredential,
    cursor: Option<String>,
    limit: usize,
}

impl Op for ListWriters {
    type Output = notify::WritersPage;
    type Error = XrpcError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, XrpcError> {
        credentials::recheck(txn, &self.credential)
            .await
            .map_err(credential_error)?;
        notify::list_writers_txn(txn, &self.space, self.cursor.as_deref(), self.limit)
            .await
            .map_err(space_error)
    }
}

type ResponseMac = (MacRequest, SharedSecret);

enum ReadKind {
    Repo,
    Commit,
    Record {
        collection: String,
        rkey: String,
    },
    Collection {
        before: RepoState,
        page: Result<CollectionPage, XrpcError>,
    },
    Records {
        cursor: Option<String>,
        limit: u32,
        exclude_values: bool,
    },
    Ops {
        cursor: Option<OplogCursor>,
        limit: u32,
        exclude_values: bool,
    },
    Blob,
    Blobs,
}

struct ReadRepo {
    space: SpaceUri,
    repo: Did,
    credential: VerifiedCredential,
    headers: HeaderMap,
    kind: ReadKind,
}

async fn read_repo(state: &State, nsid: &str, input: Input, players: Option<&Players>) -> Result<Response, XrpcError> {
    let space = parse_space(required(&input, "space")?)?;
    let repo = parse_did(required(&input, "repo")?)?;
    let credential = verify(state, &input, &space, &repo, players).await?;
    let kind = match nsid {
        "com.atproto.space.getRepo" => ReadKind::Repo,
        "com.atproto.space.getLatestCommit" => ReadKind::Commit,
        "com.atproto.space.getRecord" => {
            let collection = required(&input, "collection")?;
            validate_nsid(collection).map_err(|_| invalid("invalid collection NSID"))?;
            let rkey = required(&input, "rkey")?;
            validate_record_key(rkey).map_err(|_| invalid("invalid rkey"))?;
            ReadKind::Record {
                collection: collection.into(),
                rkey: rkey.into(),
            }
        }
        "com.atproto.space.listRecords" => {
            let cursor = parameter(&input, "cursor")?;
            let limit = page_limit(&input, 50, 1000)?;
            let exclude_values = flag(&input, "excludeValues")?;
            if let Some(collection) = parameter(&input, "collection")? {
                validate_nsid(collection).map_err(|_| invalid("invalid collection NSID"))?;
                if let Some(rkey) = cursor {
                    validate_record_key(rkey).map_err(|_| invalid_cursor())?;
                }
                let before = state
                    .shard
                    .run(CheckCollection(credential.clone()))
                    .await
                    .map_err(internal)??;
                ReadKind::Collection {
                    before,
                    page: CollectionPage::prepare(
                        state.shard.reader(),
                        &repo,
                        &space,
                        collection,
                        cursor,
                        limit as usize,
                        exclude_values,
                    )
                    .await,
                }
            } else {
                ReadKind::Records {
                    cursor: cursor.map(str::to_owned),
                    limit,
                    exclude_values,
                }
            }
        }
        "com.atproto.space.listRepoOps" => ReadKind::Ops {
            cursor: oplog_cursor(&input)?,
            limit: page_limit(&input, 100, 1000)?,
            exclude_values: flag(&input, "excludeValues")?,
        },
        "com.atproto.space.getBlob" => {
            required(&input, "cid")?
                .parse::<atproto_dasl::Cid>()
                .map_err(|_| invalid("invalid blob CID"))?;
            ReadKind::Blob
        }
        "com.atproto.space.listBlobs" => {
            page_limit(&input, 500, 1000)?;
            ReadKind::Blobs
        }
        _ => return Err(XrpcError::MethodNotImplemented),
    };
    // A read operation holds one writer-serialized view. A commit, its STAR
    // records and a credential's revocation state cannot come from different states.
    state
        .shard
        .run(ReadRepo {
            space,
            repo,
            credential,
            headers: input.headers,
            kind,
        })
        .await
        .map_err(internal)?
}

async fn check_repo(txn: &Txn<'_>, credential: &VerifiedCredential) -> Result<(), XrpcError> {
    credentials::recheck(txn, credential).await.map_err(credential_error)?;
    if txn
        .get(&keys::world_info(credential.audience()))
        .await
        .map_err(internal)?
        .is_none()
    {
        return Err(repo_not_found());
    }
    Ok(())
}

struct CheckCollection(VerifiedCredential);

impl Op for CheckCollection {
    type Output = RepoState;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<RepoState, XrpcError> {
        check_repo(txn, &self.0).await?;
        TxnStorage::new(txn, self.0.audience())
            .current_state(self.0.space())
            .await
            .map_err(protocol_error)
    }
}

impl Op for ReadRepo {
    type Output = Response;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Response, XrpcError> {
        check_repo(txn, &self.credential).await?;
        // A new reader of the roster can download the live snapshot. Older
        // operations, even without values, include DIDs of former players.
        if let ReadKind::Ops { cursor, .. } = &self.kind
            && self.space.space_type.as_str() == super::MEMBERS
            && let Some(active) = crate::world::conversion(txn, &self.repo)
                .await
                .map_err(space_error)?
                .and_then(|receipt| receipt.activation)
            && cursor
                .as_ref()
                .is_none_or(|c| c.rev < active.roster_since || (c.rev == active.roster_since && c.idx != u32::MAX))
        {
            return Err(invalid_cursor());
        }
        let mac = match &self.kind {
            ReadKind::Repo | ReadKind::Commit | ReadKind::Ops { .. } => Some(
                credentials::response_secret(txn, &self.headers, &self.credential, MacProfile::Commit)
                    .await
                    .map_err(credential_error)?,
            ),
            ReadKind::Record { .. } => Some(
                credentials::response_secret(txn, &self.headers, &self.credential, MacProfile::Record)
                    .await
                    .map_err(credential_error)?,
            ),
            _ => None,
        };
        let storage = TxnStorage::new(txn, &self.repo);
        match self.kind {
            ReadKind::Repo => repo_response(&storage, &self.space, &self.repo, mac.as_ref()).await,
            ReadKind::Commit => {
                let state = storage.current_state(&self.space).await.map_err(protocol_error)?;
                let commit = current_commit(&self.space, &self.repo, state)?.ok_or_else(repo_not_found)?;
                let mut response = Json(json!({"commit": commit})).into_response();
                attach_commit_mac(&mut response, mac.as_ref(), &commit)?;
                Ok(response)
            }
            ReadKind::Record { collection, rkey } => {
                let record = storage
                    .get_record(&self.space, &collection, &rkey)
                    .await
                    .map_err(protocol_error)?
                    .ok_or_else(|| protocol(StatusCode::BAD_REQUEST, "RecordNotFound", "record not found"))?;
                let uri = RecordUri::new(self.space, self.repo.to_string(), collection, rkey).to_string();
                let value = decode_record(&record.value)?;
                let mut response = Json(json!({"uri": uri, "cid": record.cid, "value": value})).into_response();
                if let Some((request, secret)) = mac {
                    let cid = record.cid.parse().map_err(internal)?;
                    let headers = record_mac_headers(&uri, &cid, &request, &secret).map_err(internal)?;
                    attach_mac(&mut response, &headers)?;
                }
                Ok(response)
            }
            ReadKind::Collection { before, page } => CollectionPage::release(page, &storage, &self.space, before).await,
            ReadKind::Records {
                cursor,
                limit,
                exclude_values,
            } => records_response(&storage, &self.space, cursor.as_deref(), limit, exclude_values).await,
            ReadKind::Ops {
                cursor,
                limit,
                exclude_values,
            } => {
                ops_response(
                    &storage,
                    &self.space,
                    &self.repo,
                    cursor.as_ref(),
                    limit,
                    exclude_values,
                    mac.as_ref(),
                )
                .await
            }
            ReadKind::Blob => Err(protocol(StatusCode::BAD_REQUEST, "BlobNotFound", "blob not found")),
            // write_as_world rejects blob references. This is the actual empty
            // blob set, not an unavailable storage service reported as success.
            ReadKind::Blobs => Ok(Json(json!({"cids": []})).into_response()),
        }
    }
}

async fn repo_response(
    storage: &TxnStorage<'_, '_>,
    space: &SpaceUri,
    repo: &Did,
    mac: Option<&ResponseMac>,
) -> Result<Response, XrpcError> {
    let state = storage.current_state(space).await.map_err(protocol_error)?;
    let commit = current_commit(space, repo, state)?.ok_or_else(repo_not_found)?;
    let mut writer = RepoStarWriter::new(Vec::new(), &commit).map_err(internal)?;
    let mut collections = storage.list_collections(space).await.map_err(protocol_error)?;
    // The slash is part of the path: `a.b.c.d/` precedes
    // `a.b.c/`, despite collection-only lexical ordering.
    collections.sort_by(|left, right| left.bytes().chain(*b"/").cmp(right.bytes().chain(*b"/")));
    for collection in collections {
        let mut cursor = None;
        loop {
            let page = storage
                .list_records(space, &collection, cursor.as_deref(), 256, true)
                .await
                .map_err(protocol_error)?;
            for record in page.records {
                writer
                    .write_record(&record.collection, &record.rkey, &record.value)
                    .map_err(internal)?;
            }
            cursor = page.cursor;
            if cursor.is_none() {
                break;
            }
        }
    }
    writer.write_end().map_err(internal)?;
    let mut response = Response::new(Body::from(writer.into_inner()));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(STAR_MEDIA_TYPE));
    attach_commit_mac(&mut response, mac, &commit)?;
    Ok(response)
}

async fn records_response(
    storage: &TxnStorage<'_, '_>,
    space: &SpaceUri,
    cursor: Option<&str>,
    limit: u32,
    exclude_values: bool,
) -> Result<Response, XrpcError> {
    let mut records = Vec::with_capacity(limit as usize);
    let mut next = None;
    let mut remaining = limit;
    let (resume_collection, resume_rkey) = match cursor {
        Some(raw) => {
            let (collection, rkey) = raw
                .split_once('\u{1}')
                .map_or((raw, None), |(collection, rkey)| (collection, Some(rkey)));
            if collection.is_empty() {
                return Err(invalid_cursor());
            }
            (Some(collection), rkey)
        }
        None => (None, None),
    };
    if let Some(rkey) = resume_rkey {
        validate_record_key(rkey).map_err(|_| invalid_cursor())?;
    }
    let collections = storage.list_collections(space).await.map_err(protocol_error)?;
    for collection in collections {
        if remaining == 0 {
            break;
        }
        if resume_collection.is_some_and(|from| collection.as_str() < from) {
            continue;
        }
        let within = if resume_collection == Some(collection.as_str()) {
            resume_rkey
        } else {
            None
        };
        let page = storage
            .list_records(space, &collection, within, remaining, true)
            .await
            .map_err(protocol_error)?;
        remaining -= u32::try_from(page.records.len()).map_err(internal)?;
        if remaining == 0 {
            next = page
                .records
                .last()
                .map(|record| format!("{collection}\u{1}{}", record.rkey));
        }
        for record in page.records {
            let mut value = json!({"collection": record.collection, "rkey": record.rkey, "cid": record.cid});
            if !exclude_values {
                value
                    .as_object_mut()
                    .ok_or(XrpcError::Internal)?
                    .insert("value".into(), decode_record(&record.value)?);
            }
            records.push(value);
        }
    }
    let mut response = json!({"records": records});
    if let Some(cursor) = next {
        response
            .as_object_mut()
            .ok_or(XrpcError::Internal)?
            .insert("cursor".into(), cursor.into());
    }
    Ok(Json(response).into_response())
}

async fn ops_response(
    storage: &TxnStorage<'_, '_>,
    space: &SpaceUri,
    repo: &Did,
    cursor: Option<&OplogCursor>,
    limit: u32,
    exclude_values: bool,
    mac: Option<&ResponseMac>,
) -> Result<Response, XrpcError> {
    let page = storage.read_oplog(space, cursor, limit).await.map_err(protocol_error)?;
    let commit = current_commit(space, repo, page.state)?.ok_or_else(repo_not_found)?;
    let next = if page.ops.len() < limit as usize {
        None
    } else {
        page.ops
            .last()
            .map(|entry| OplogCursor::new(entry.rev.clone(), entry.idx).to_token())
    };
    let mut ops = Vec::with_capacity(page.ops.len());
    for entry in page.ops {
        let collection = entry.collection.ok_or(XrpcError::Internal)?;
        let rkey = entry.rkey.ok_or(XrpcError::Internal)?;
        let mut value =
            json!({"rev": entry.rev, "collection": collection, "rkey": rkey, "cid": entry.cid, "prev": entry.prev});
        if !exclude_values && let Some(bytes) = entry.value {
            value
                .as_object_mut()
                .ok_or(XrpcError::Internal)?
                .insert("value".into(), decode_record(&bytes)?);
        }
        ops.push(value);
    }
    let mut value = json!({"ops": ops, "commit": commit});
    if let Some(cursor) = next {
        value
            .as_object_mut()
            .ok_or(XrpcError::Internal)?
            .insert("cursor".into(), cursor.into());
    }
    let mut response = Json(value).into_response();
    attach_commit_mac(&mut response, mac, &commit)?;
    Ok(response)
}

fn decode_record(bytes: &[u8]) -> Result<Value, XrpcError> {
    atproto_dasl::atproto_json::from_slice(bytes).map_err(internal)
}

fn repo_not_found() -> XrpcError {
    protocol(
        StatusCode::BAD_REQUEST,
        "RepoNotFound",
        "repo does not exist here or has no commit in this Space",
    )
}

fn current_commit(space: &SpaceUri, repo: &Did, state: RepoState) -> Result<Option<Commit>, XrpcError> {
    match (state.set_hash, state.rev) {
        (None, None) => Ok(None),
        (Some(bytes), Some(rev)) => Ok(Some(create_commit(
            &LtHash::from_state_bytes(&bytes).map_err(internal)?,
            &CommitContext {
                space: space.to_string(),
                repo: repo.to_string(),
                rev,
            },
        ))),
        _ => Err(XrpcError::Internal),
    }
}

fn attach_mac(response: &mut Response, headers: &MacHeaders) -> Result<(), XrpcError> {
    for (name, value) in [
        (headers.covered_name, &headers.covered),
        (SIGNATURE_INPUT_HEADER, &headers.signature_input),
        (SIGNATURE_HEADER, &headers.signature),
    ] {
        response.headers_mut().insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(value).map_err(internal)?,
        );
    }
    Ok(())
}

fn attach_commit_mac(response: &mut Response, mac: Option<&ResponseMac>, commit: &Commit) -> Result<(), XrpcError> {
    if let Some((request, secret)) = mac {
        attach_mac(response, &commit.mac_headers(request, secret).map_err(internal)?)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct SpaceInput {
    space: String,
}

#[derive(Deserialize)]
struct RevocationInput {
    space: String,
    credentials: Vec<String>,
}

enum Notification {
    Write(notify::NotifyRepoUpdate),
    Revoked(Vec<String>),
}

struct Receive {
    space: SpaceUri,
    issuer: String,
    audience: String,
    notification: Notification,
}

impl Op for Receive {
    type Output = ();
    type Error = SpaceError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        // Notifications for a repo host name the hosted bare DID, not the
        // authority or an arbitrary service fragment.
        if !matches!(self.notification, Notification::Write(_))
            && (self.audience.contains('#') || txn.get(&keys::world_info(&Did::new(&self.audience))).await?.is_none())
        {
            return Err(SpaceError::NotAuthorized);
        }
        match self.notification {
            Notification::Write(payload) => {
                notify::receive_write(txn, &self.space, &self.issuer, &self.audience, payload).await
            }
            Notification::Revoked(jtis) => notify::receive_revocation(txn, &self.space, &self.issuer, &jtis).await,
        }
    }
}

async fn receive_notify(state: &State, nsid: &str, caller: Caller, input: &Input) -> Result<Response, XrpcError> {
    let Caller::Service {
        did: issuer, audience, ..
    } = caller
    else {
        return Err(XrpcError::AuthRequired);
    };
    let (space, notification) = match nsid {
        notify::NOTIFY_REPO_UPDATE_NSID => {
            let value: notify::NotifyRepoUpdate = body(input)?;
            (parse_space(&value.space)?, Notification::Write(value))
        }
        notify::NOTIFY_CREDENTIALS_REVOKED_NSID => {
            let value: RevocationInput = body(input)?;
            if !(1..=100).contains(&value.credentials.len()) || value.credentials.iter().any(String::is_empty) {
                return Err(invalid("credentials must name 1 to 100 nonempty credential IDs"));
            }
            (parse_space(&value.space)?, Notification::Revoked(value.credentials))
        }
        _ => return Err(XrpcError::MethodNotImplemented),
    };
    state
        .shard
        .run(Receive {
            space,
            issuer,
            audience,
            notification,
        })
        .await
        .map_err(internal)?
        .map_err(space_error)?;
    Ok(StatusCode::OK.into_response())
}

struct Authority {
    invited: bool,
    actor: Actor,
    world: Did,
}

impl Authority {
    fn from_caller(caller: Caller, world: Did, invited: bool) -> Result<Self, XrpcError> {
        let actor = Actor::from_caller(caller, world.clone()).map_err(space_error)?;
        Ok(Self { invited, actor, world })
    }

    async fn check(&self, txn: &Txn<'_>) -> Result<Policy, XrpcError> {
        // Private roster and cast changes must use Motet's invitation-aware methods.
        if self.invited
            || crate::world::conversion(txn, &self.world)
                .await
                .map_err(space_error)?
                .is_some()
        {
            super::require_public_scenes(txn, &self.world)
                .await
                .map_err(space_error)?;
        }
        self.actor.check_fresh(txn).await.map_err(space_error)?;
        self.actor.policy(txn).await.map_err(space_error)
    }

    async fn archived(&self, txn: &Txn<'_>) -> Result<bool, XrpcError> {
        crate::world::archived(txn, &self.world).await.map_err(internal)
    }

    async fn consume(&self, txn: &mut Txn<'_>) -> Result<(), XrpcError> {
        self.actor.consume(txn).await.map_err(space_error)
    }

    async fn can_inspect(&self, txn: &Txn<'_>, policy: &Policy, space: &SpaceUri) -> Result<bool, XrpcError> {
        if super::access_txn(txn, space, Some(self.actor.member.as_str()))
            .await
            .map_err(space_error)?
            .read
        {
            return Ok(true);
        }
        Self::can_manage(policy, space)
    }

    fn can_manage(policy: &Policy, space: &SpaceUri) -> Result<bool, XrpcError> {
        for verb in [SpaceManageVerb::Update, SpaceManageVerb::Delete] {
            match policy.manage(space, verb) {
                Ok(()) => return Ok(true),
                Err(SpaceError::NotAuthorized) => {}
                Err(error) => return Err(space_error(error)),
            }
        }
        Ok(false)
    }

    async fn audit(&self, txn: &mut Txn<'_>, action: &str, subject: &str) -> Result<(), XrpcError> {
        self.actor.audit(txn, action, subject).await.map_err(space_error)
    }
}

struct Delegation {
    invited: bool,
    actor: Actor,
    space: SpaceUri,
}

impl Op for Delegation {
    type Output = String;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<String, SpaceError> {
        self.actor.check_fresh(txn).await?;
        self.actor
            .policy(txn)
            .await?
            .space(&self.space, None, SpaceAction::Read)?;
        let authority = Did::new(&self.space.space_did);
        let hosted = credentials::locally_hosted(txn, &authority).await?;
        if self.invited {
            // A World signature hides the individual player from a remote authority.
            if !hosted {
                return Err(SpaceError::NotAuthorized);
            }
            super::require_public_scenes(txn, &self.actor.world).await?;
            if authority != self.actor.world {
                super::require_public_scenes(txn, &authority).await?;
            }
        }
        let local = if hosted {
            let info = super::info_txn(txn, &self.space).await?;
            super::require_live(&info)?;
            Some(info)
        } else {
            None
        };
        let key = txn
            .key(&self.actor.world, crate::keys::Purpose::Signing)
            .await?
            .ok_or(SpaceError::NotAuthorized)?;
        let token = create_delegation_token(self.actor.world.as_str(), &self.space, &key, DELEGATION_TOKEN_TTL_SECS)?;
        if let Some(info) = local {
            credentials::remember_delegation(
                txn,
                &self.actor.world,
                &self.actor.member,
                &self.space,
                &info.generation,
                &token,
            )
            .await?;
        }
        self.actor.check_fresh(txn).await?;
        Ok(token)
    }
}

async fn delegation(state: &State, caller: Caller, input: &Input, invited: bool) -> Result<Response, XrpcError> {
    let space = parse_space(required(input, "space")?)?;
    let world = Actor::world(&caller).map_err(space_error)?;
    let actor = Actor::from_caller(caller, world).map_err(space_error)?;
    let token = state
        .shard
        .run(Delegation { invited, actor, space })
        .await
        .map_err(internal)?
        .map_err(space_error)?;
    Ok(Json(json!({"token": token})).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordInput {
    space: String,
    repo: String,
    collection: String,
    rkey: Option<String>,
    record: Option<Value>,
    #[serde(default)]
    swap_record: Swap,
    // World records always use the compiled schema, including when callers
    // opt out of optional validation. Deserialize the wire flag's real type.
    #[serde(rename = "validate")]
    _validate: Option<bool>,
}

#[derive(Deserialize)]
#[serde(tag = "$type")]
enum BatchWrite {
    #[serde(rename = "com.atproto.space.applyWrites#create")]
    Create {
        collection: String,
        rkey: Option<String>,
        value: Value,
    },
    #[serde(rename = "com.atproto.space.applyWrites#update")]
    Update {
        collection: String,
        rkey: String,
        value: Value,
    },
    #[serde(rename = "com.atproto.space.applyWrites#delete")]
    Delete { collection: String, rkey: String },
}

#[derive(Deserialize)]
struct BatchInput {
    space: String,
    repo: String,
    writes: Vec<BatchWrite>,
    #[serde(rename = "validate")]
    _validate: Option<bool>,
}

#[derive(Default)]
enum Swap {
    #[default]
    Unchecked,
    Absent,
    Cid(String),
}

impl<'de> Deserialize<'de> for Swap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<String>::deserialize(deserializer)?.map_or(Self::Absent, Self::Cid))
    }
}

enum WriteKind {
    Create,
    Put,
    Update,
    Delete,
}

struct PendingWrite {
    kind: WriteKind,
    collection: String,
    rkey: String,
    value: Option<Vec<u8>>,
    swap: Swap,
}

struct WriteRecords {
    authority: Authority,
    space: SpaceUri,
    writes: Vec<PendingWrite>,
    batch: bool,
}

fn archived_world() -> XrpcError {
    protocol(
        StatusCode::CONFLICT,
        "Conflict",
        "the World is not accepting Space changes",
    )
}

// A GM can have roles outside the ordinary roster. Deleting only their
// membership removes those grants without changing anyone else's access.
async fn check_removals(txn: &Txn<'_>, world: &Did, space: &SpaceUri, writes: &[SpaceWrite]) -> Result<(), XrpcError> {
    let info = require_active_world(txn, world).await.map_err(space_error)?;
    for write in writes {
        if write.action != OpAction::Delete
            || write.collection != Membership::NSID
            || write.rkey == info.owner.as_str()
            || super::record_txn(txn, space, &write.collection, &write.rkey)
                .await
                .map_err(space_error)?
                .is_none()
        {
            return Err(archived_world());
        }
    }
    Ok(())
}

impl Op for WriteRecords {
    type Output = Value;
    type Error = XrpcError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<Value, XrpcError> {
        self.authority.consume(txn).await?;
        let policy = self.authority.check(txn).await?;
        let mut writes = Vec::with_capacity(self.writes.len());
        let mut actions = Vec::with_capacity(self.writes.len());
        for pending in self.writes {
            let prior = if matches!(pending.kind, WriteKind::Put) || !matches!(pending.swap, Swap::Unchecked) {
                super::record_txn(txn, &self.space, &pending.collection, &pending.rkey)
                    .await
                    .map_err(space_error)?
            } else {
                None
            };
            let swap = match pending.swap {
                Swap::Unchecked => None,
                Swap::Absent if prior.is_none() => None,
                Swap::Cid(cid) if prior.as_ref().is_some_and(|record| record.cid == cid) => Some(cid),
                Swap::Absent | Swap::Cid(_) => return Err(space_error(SpaceError::Conflict)),
            };
            let action = match pending.kind {
                WriteKind::Create => OpAction::Create,
                WriteKind::Update => OpAction::Update,
                WriteKind::Delete => OpAction::Delete,
                WriteKind::Put => {
                    if prior.is_some() {
                        OpAction::Update
                    } else {
                        OpAction::Create
                    }
                }
            };
            actions.push(action);
            writes.push(SpaceWrite {
                action,
                collection: pending.collection,
                rkey: pending.rkey,
                value: pending.value,
                swap,
            });
        }
        policy.records(txn, &self.space, &writes).await.map_err(space_error)?;
        if self.authority.archived(txn).await? {
            check_removals(txn, &self.authority.world, &self.space, &writes).await?;
        }
        let committed = super::write_as_world(txn, &self.space, writes)
            .await
            .map_err(space_error)?;
        let mut results = Vec::with_capacity(committed.results.len());
        for (result, action) in committed.results.into_iter().zip(actions) {
            let audit_action = match action {
                OpAction::Create => "create",
                OpAction::Update => "update",
                OpAction::Delete => "delete",
            };
            self.authority.audit(txn, audit_action, &result.uri).await?;
            let mut result = if action == OpAction::Delete {
                json!({})
            } else {
                json!({"uri": result.uri, "cid": result.cid.ok_or(XrpcError::Internal)?, "validationStatus": "valid"})
            };
            if self.batch {
                result.as_object_mut().ok_or(XrpcError::Internal)?.insert(
                    "$type".into(),
                    match action {
                        OpAction::Create => "com.atproto.space.applyWrites#createResult",
                        OpAction::Update => "com.atproto.space.applyWrites#updateResult",
                        OpAction::Delete => "com.atproto.space.applyWrites#deleteResult",
                    }
                    .into(),
                );
            }
            results.push(result);
        }
        if self.batch {
            Ok(json!({"results": results}))
        } else {
            results.into_iter().next().ok_or(XrpcError::Internal)
        }
    }
}

fn encode_record(value: &Value) -> Result<Vec<u8>, XrpcError> {
    atproto_dasl::to_vec_from_json(value).map_err(|error| invalid(error.to_string()))
}

fn generated_rkey(collection: &str) -> Result<String, XrpcError> {
    for (nsid, schema) in motet_lexicons::SCHEMAS {
        if *nsid == collection {
            let schema: Value = serde_json::from_str(schema).map_err(internal)?;
            if let Some(literal) = schema
                .get("defs")
                .and_then(|defs| defs.get("main"))
                .and_then(|main| main.get("key"))
                .and_then(Value::as_str)
                .and_then(|key| key.strip_prefix("literal:"))
            {
                return Ok(literal.into());
            }
            break;
        }
    }
    Ok(Tid::new().to_string())
}

async fn write_records(
    state: &State,
    nsid: &str,
    caller: Caller,
    input: &Input,
    invited: bool,
) -> Result<Response, XrpcError> {
    let batch = nsid == "com.atproto.space.applyWrites";
    let (space, repo, writes) = if batch {
        let request: BatchInput = body(input)?;
        if request.writes.is_empty() || request.writes.len() > 200 {
            return Err(invalid("writes must contain 1 to 200 entries"));
        }
        let writes = request
            .writes
            .into_iter()
            .map(|write| {
                let (kind, collection, rkey, value) = match write {
                    BatchWrite::Create {
                        collection,
                        rkey,
                        value,
                    } => {
                        let rkey = rkey.map_or_else(|| generated_rkey(&collection), Ok)?;
                        (WriteKind::Create, collection, rkey, Some(encode_record(&value)?))
                    }
                    BatchWrite::Update {
                        collection,
                        rkey,
                        value,
                    } => (WriteKind::Update, collection, rkey, Some(encode_record(&value)?)),
                    BatchWrite::Delete { collection, rkey } => (WriteKind::Delete, collection, rkey, None),
                };
                Ok(PendingWrite {
                    kind,
                    collection,
                    rkey,
                    value,
                    swap: Swap::Unchecked,
                })
            })
            .collect::<Result<Vec<_>, XrpcError>>()?;
        (parse_space(&request.space)?, request.repo, writes)
    } else {
        let request: RecordInput = body(input)?;
        let kind = match nsid {
            "com.atproto.space.createRecord" => WriteKind::Create,
            "com.atproto.space.putRecord" => WriteKind::Put,
            "com.atproto.space.deleteRecord" => WriteKind::Delete,
            _ => return Err(XrpcError::MethodNotImplemented),
        };
        let rkey = match request.rkey {
            Some(rkey) => rkey,
            None if matches!(kind, WriteKind::Create) => generated_rkey(&request.collection)?,
            None => return Err(invalid("missing rkey")),
        };
        let value = if matches!(kind, WriteKind::Delete) {
            None
        } else {
            Some(encode_record(
                &request.record.ok_or_else(|| invalid("missing record"))?,
            )?)
        };
        (
            parse_space(&request.space)?,
            request.repo,
            vec![PendingWrite {
                kind,
                collection: request.collection,
                rkey,
                value,
                swap: request.swap_record,
            }],
        )
    };
    // The request identifies the target World, never the acting member.
    if repo != space.space_did {
        return Err(XrpcError::AuthRequired);
    }
    let authority = Authority::from_caller(caller, parse_did(&repo)?, invited)?;
    let value = state
        .shard
        .run(WriteRecords {
            authority,
            space,
            writes,
            batch,
        })
        .await
        .map_err(internal)??;
    Ok(Json(value).into_response())
}

#[derive(Deserialize)]
struct CreateInput {
    #[serde(rename = "type")]
    space_type: String,
    skey: Option<String>,
    access: AccessRecord,
    index: Option<bool>,
}

struct Create {
    authority: Authority,
    space: SpaceUri,
    access: AccessRecord,
    indexed: bool,
}

impl Op for Create {
    type Output = Value;
    type Error = XrpcError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<Value, XrpcError> {
        self.authority.consume(txn).await?;
        let policy = self.authority.check(txn).await?;
        policy
            .manage(&self.space, SpaceManageVerb::Create)
            .map_err(space_error)?;
        policy
            .access_change(&self.space, None, Some(&self.access))
            .map_err(space_error)?;
        if self.authority.archived(txn).await? {
            return Err(archived_world());
        }
        let committed = super::create(txn, &self.space, self.access, self.indexed)
            .await
            .map_err(|error| match error {
                SpaceError::Conflict => protocol(StatusCode::BAD_REQUEST, "SpaceAlreadyExists", "Space already exists"),
                other => space_error(other),
            })?;
        self.authority
            .audit(txn, "createSpace", &self.space.to_string())
            .await?;
        let access = committed.results.into_iter().next().ok_or(XrpcError::Internal)?;
        let mut response = json!({"space": self.space.to_string(), "access": {"uri": access.uri, "cid": access.cid.ok_or(XrpcError::Internal)?}});
        if self.indexed {
            let info = super::info_txn(txn, &self.space).await.map_err(space_error)?;
            let members = super::world_space(&self.authority.world, super::MEMBERS).map_err(space_error)?;
            let row = super::record_txn(txn, &members, "group.opensocial.space", &info.generation)
                .await
                .map_err(space_error)?
                .ok_or(XrpcError::Internal)?;
            response.as_object_mut().ok_or(XrpcError::Internal)?.insert("index".into(), json!({"uri": RecordUri::new(members, self.authority.world.to_string(), "group.opensocial.space".into(), row.rkey).to_string(), "cid": row.cid}));
        }
        Ok(response)
    }
}

fn require_modality(space: &SpaceUri) -> Result<(), XrpcError> {
    if matches!(space.space_type.as_str(), super::META | super::MEMBERS) {
        Err(protocol(
            StatusCode::BAD_REQUEST,
            "ReservedSpace",
            "meta and members Spaces are reserved",
        ))
    } else {
        Ok(())
    }
}

async fn create_space(state: &State, caller: Caller, input: &Input, invited: bool) -> Result<Response, XrpcError> {
    let request: CreateInput = body(input)?;
    let world = Actor::world(&caller).map_err(space_error)?;
    let authority = Authority::from_caller(caller, world.clone(), invited)?;
    let skey = request.skey.unwrap_or_else(|| Tid::new().to_string());
    let space = parse_space(&format!("{SPACE_URI_PREFIX}{world}/{}/{skey}", request.space_type))?;
    require_modality(&space)?;
    let result = state
        .shard
        .run(Create {
            authority,
            space,
            access: request.access,
            indexed: request.index.unwrap_or(true),
        })
        .await
        .map_err(internal)??;
    Ok(Json(result).into_response())
}

enum DeleteMode {
    Group,
    Standard,
}

struct Delete {
    authority: Authority,
    space: SpaceUri,
    mode: DeleteMode,
}

impl Op for Delete {
    type Output = ();
    type Error = XrpcError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<(), XrpcError> {
        self.authority.consume(txn).await?;
        self.authority
            .check(txn)
            .await?
            .manage(&self.space, SpaceManageVerb::Delete)
            .map_err(space_error)?;
        require_modality(&self.space)?;
        // Every write needs this audit destination.
        if self.space.space_type.as_str() == super::GMS {
            return Err(XrpcError::AuthRequired);
        }
        if self.authority.archived(txn).await? {
            if matches!(self.mode, DeleteMode::Standard)
                && super::info_txn(txn, &self.space).await.map_err(space_error)?.deleted
            {
                return Ok(());
            }
            return Err(archived_world());
        }
        match super::delete(txn, &self.space).await {
            Err(SpaceError::Deleted) if matches!(self.mode, DeleteMode::Standard) => return Ok(()),
            result => result.map_err(space_error)?,
        }
        self.authority.audit(txn, "deleteSpace", &self.space.to_string()).await
    }
}

async fn delete_space(
    state: &State,
    caller: Caller,
    input: &Input,
    mode: DeleteMode,
    invited: bool,
) -> Result<Response, XrpcError> {
    let request: SpaceInput = body(input)?;
    let space = parse_space(&request.space)?;
    let authority = Authority::from_caller(caller, Did::new(&space.space_did), invited)?;
    state
        .shard
        .run(Delete { authority, space, mode })
        .await
        .map_err(internal)??;
    Ok(StatusCode::OK.into_response())
}

struct ListSpaces {
    authority: Authority,
    cursor: Option<String>,
    kind: Option<String>,
    limit: usize,
}

impl Op for ListSpaces {
    type Output = Value;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Value, XrpcError> {
        let policy = self.authority.check(txn).await?;
        let rows = txn
            .scan(&keys::space_inventory(&self.authority.world), usize::MAX)
            .await
            .map_err(|error| space_error(error.into()))?;
        let mut entries = Vec::new();
        for (_, value) in rows {
            let info: super::SpaceInfo = super::decode(&value).map_err(space_error)?;
            if info.deleted
                || self
                    .kind
                    .as_deref()
                    .is_some_and(|kind| kind != info.space.space_type.as_str())
                || self
                    .cursor
                    .as_deref()
                    .is_some_and(|cursor| info.space.to_string().as_str() <= cursor)
            {
                continue;
            }
            if self.authority.can_inspect(txn, &policy, &info.space).await? {
                entries.push(info);
            }
        }
        entries.sort_by_key(|info| info.space.to_string());
        let more = entries.len() > self.limit;
        entries.truncate(self.limit);
        let next = if more {
            entries.last().map(|info| info.space.to_string())
        } else {
            None
        };
        let mut spaces = Vec::with_capacity(entries.len());
        for info in entries {
            let space = info.space;
            let mut view = serde_json::Map::new();
            view.insert("space".into(), space.to_string().into());
            let state = super::storage::current_state_txn(txn, &self.authority.world, &space)
                .await
                .map_err(protocol_error)?;
            if let Some(commit) = current_commit(&space, &self.authority.world, state)? {
                view.insert("repoRev".into(), commit.rev.into());
                view.insert(
                    "data".into(),
                    serde_json::to_value(LexBytes(commit.data)).map_err(internal)?,
                );
            }
            if let Some(rev) = notify::space_rev(txn, &space).await.map_err(space_error)? {
                view.insert("spaceRev".into(), rev.into());
            }
            spaces.push(view);
        }
        let mut value = json!({"spaces": spaces});
        if let Some(cursor) = next {
            value
                .as_object_mut()
                .ok_or(XrpcError::Internal)?
                .insert("cursor".into(), cursor.into());
        }
        self.authority.actor.check_fresh(txn).await.map_err(space_error)?;
        Ok(value)
    }
}

async fn list_spaces(state: &State, caller: Caller, input: &Input, invited: bool) -> Result<Response, XrpcError> {
    let world = Actor::world(&caller).map_err(space_error)?;
    if let Some(space_did) = parameter(input, "spaceDid")? {
        validate_did(space_did).map_err(|_| invalid("invalid spaceDid"))?;
        if space_did != world.as_str() {
            return Err(XrpcError::AuthRequired);
        }
    }
    let kind = parameter(input, "spaceType")?;
    if let Some(kind) = kind {
        validate_nsid(kind).map_err(|_| invalid("invalid spaceType"))?;
    }
    let cursor = parameter(input, "cursor")?;
    if cursor.is_some_and(|value| SpaceUri::parse(value).is_err()) {
        return Err(invalid_cursor());
    }
    let authority = Authority::from_caller(caller, world, invited)?;
    let value = state
        .shard
        .run(ListSpaces {
            authority,
            cursor: cursor.map(str::to_owned),
            kind: kind.map(str::to_owned),
            limit: page_limit(input, 50, 100)? as usize,
        })
        .await
        .map_err(internal)??;
    Ok(Json(value).into_response())
}

struct Describe {
    authority: Authority,
    space: SpaceUri,
}

impl Op for Describe {
    type Output = Value;
    type Error = XrpcError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Value, XrpcError> {
        let policy = self.authority.check(txn).await?;
        if !Authority::can_manage(&policy, &self.space)? {
            return Err(protocol(
                StatusCode::BAD_REQUEST,
                "NotAuthorized",
                "not authorized for this Space",
            ));
        }
        let info = super::info_txn(txn, &self.space).await.map_err(space_error)?;
        super::require_live(&info).map_err(space_error)?;
        let public_read = super::access_txn(txn, &self.space, None)
            .await
            .map_err(space_error)?
            .read;
        // The effective member list is derived from opensocial grants. We do
        // not store or publish any separate policy or ACL records.
        let mut policy = json!({"$type": "com.atproto.memberspace.policy", "publicRead": public_read});
        if let Some(clients) = info.allowed_clients {
            policy
                .as_object_mut()
                .ok_or(XrpcError::Internal)?
                .insert("allowedApps".into(), json!(clients));
        }
        self.authority.actor.check_fresh(txn).await.map_err(space_error)?;
        Ok(json!({"space": self.space.to_string(), "policy": policy}))
    }
}

async fn describe_space(state: &State, caller: Caller, input: &Input, invited: bool) -> Result<Response, XrpcError> {
    let space = parse_space(required(input, "space")?)?;
    let authority = Authority::from_caller(caller, Did::new(&space.space_did), invited)?;
    let result = state
        .shard
        .run(Describe { authority, space })
        .await
        .map_err(internal)??;
    Ok(Json(result).into_response())
}

struct Members {
    authority: Authority,
    space: SpaceUri,
    cursor: Option<String>,
    limit: u32,
}

impl Op for Members {
    type Output = Value;
    type Error = XrpcError;
    async fn run(self, txn: &mut Txn<'_>) -> Result<Value, XrpcError> {
        let policy = self.authority.check(txn).await?;
        // A roster query must not distinguish an inaccessible Space from an absent one.
        match super::info_txn(txn, &self.space).await {
            Ok(info) if !info.deleted => (),
            Ok(_) | Err(SpaceError::NotFound | SpaceError::Deleted) => return Err(XrpcError::AuthRequired),
            Err(error) => return Err(space_error(error)),
        }
        if !self.authority.can_inspect(txn, &policy, &self.space).await? {
            return Err(XrpcError::AuthRequired);
        }
        let roster = super::world_space(&self.authority.world, super::MEMBERS).map_err(space_error)?;
        if !self.authority.can_inspect(txn, &policy, &roster).await? {
            return Err(XrpcError::AuthRequired);
        }
        let mut members = std::collections::BTreeMap::new();
        let mut cursor = None;
        loop {
            let page = {
                let storage = TxnStorage::new(txn, &self.authority.world);
                storage
                    .list_records(&roster, "group.opensocial.membership", cursor.as_deref(), 256, true)
                    .await
                    .map_err(protocol_error)?
            };
            for row in page.records {
                let membership: motet_lexicons::group_opensocial_membership::Membership =
                    super::record_value(&row).map_err(space_error)?;
                if membership.member == self.authority.world.as_str() {
                    continue;
                }
                let access = super::access::granted_access_txn(txn, &self.space, &membership.member)
                    .await
                    .map_err(space_error)?;
                if access.read || access.write {
                    members.insert(
                        membership.member.clone(),
                        json!({"did": membership.member, "read": access.read, "write": access.write}),
                    );
                }
            }
            cursor = page.cursor;
            if cursor.is_none() {
                break;
            }
        }
        let mut page: Vec<_> = members
            .into_iter()
            .filter(|(did, _)| self.cursor.as_ref().is_none_or(|cursor| did > cursor))
            .take(self.limit as usize + 1)
            .collect();
        let more = page.len() > self.limit as usize;
        page.truncate(self.limit as usize);
        let cursor = if more {
            page.last().map(|(did, _)| did.clone())
        } else {
            None
        };
        let members: Vec<_> = page.into_iter().map(|(_, member)| member).collect();
        let mut result = json!({"members": members});
        if let Some(cursor) = cursor {
            result
                .as_object_mut()
                .ok_or(XrpcError::Internal)?
                .insert("cursor".into(), cursor.into());
        }
        self.authority.actor.check_fresh(txn).await.map_err(space_error)?;
        Ok(result)
    }
}

async fn list_members(state: &State, caller: Caller, input: &Input, invited: bool) -> Result<Response, XrpcError> {
    let space = parse_space(required(input, "space")?)?;
    let authority = Authority::from_caller(caller, Did::new(&space.space_did), invited)?;
    let cursor = parameter(input, "cursor")?;
    if cursor.is_some_and(|value| validate_did(value).is_err()) {
        return Err(invalid_cursor());
    }
    let result = state
        .shard
        .run(Members {
            authority,
            space,
            cursor: cursor.map(str::to_owned),
            limit: page_limit(input, 100, 1000)?,
        })
        .await
        .map_err(internal)??;
    Ok(Json(result).into_response())
}

#[cfg(test)]
mod invited_tests;
