//! Acquire an attested, key-bound sync credential through a signed-in member's PDS.

use std::{fmt, sync::Arc};

use atproto_client::client::{Auth, CallLimits, DpopBody, xrpc_call_with_limits};
use atproto_identity::key::{KeyData, KeyType, generate_key, identify_key, to_public};
use atproto_identity::model::{Document, VerificationMethod};
use atproto_identity::traits::IdentityResolver;
use atproto_record::tid::Tid;
use atproto_space::credential::{CLOCK_SKEW_SECS, DELEGATION_TOKEN_TTL_SECS};
use atproto_space::{SpaceUri, verify_delegation_token, verify_space_credential};
use atproto_space_client::{SpaceAccess, SpaceCredentialGrant, WriterPage, kem_key_from_document};
use chrono::Utc;
use motet_lexicons::at_motet_pilot_space_membersscene::NSID as MEMBERS_SCENE;
use motet_net::Fetcher;
use reqwest::header::HeaderMap;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;
use url::Url;

use crate::auth::pds::{PdsClient, PdsError, validate_endpoint};
use crate::auth::store::SessionRef;

use super::access::SpaceGeneration;
use super::snapshot::{self, RepoHost, VerifiedSceneRepo};

#[path = "reader.rs"]
mod reader;
pub use reader::{ReaderError, ReaderRequest};
#[path = "roster.rs"]
pub(super) mod roster;
pub use roster::{MemberScenes, RosterError};
#[path = "scene.rs"]
mod scene;
pub(crate) use scene::{MAX_PLAY_SEQUENCE, SoleScene};
pub use scene::{SceneError, SceneSelection, SelectionError, StagedScene};
#[path = "draft.rs"]
pub(super) mod draft;
#[path = "progress.rs"]
mod progress;
pub(super) use progress::Progress;
pub(crate) use progress::activity_marks;
pub(crate) use roster::directory::DirectoryScope;
#[path = "coordinator.rs"]
mod coordinator;
pub(super) use coordinator::REQUEST_TIMEOUT;
pub use coordinator::{SceneReadError, SceneRuntime};

const AUTHORIZE: &str = "xrpc/com.atproto.space.authorizeSpaceSync";
const PDS_SERVICE: &str = "#atproto_pds";
const TENOR_SERVICE: &str = "#motet_tenor";
const MEMBERS: &str = "group.opensocial.members";

#[derive(Debug, Error)]
pub enum Error {
    #[error("expected the World's canonical members or members-scene Space")]
    Space,
    #[error("the World is not hosted at the configured authority")]
    Authority,
    #[error("the sponsor is not a personal PDS account")]
    Sponsor,
    #[error("the delegate token did not verify for this member and Space")]
    Delegation,
    #[error("the sync credential did not verify for this authority, app, and binding key")]
    Credential,
    #[error("the credential is not usable by this session for this Space")]
    Binding,
    #[error("an identity could not be resolved")]
    Unavailable,
    #[error("the Space authority could not be contacted")]
    AuthorityTransport,
    #[error("the Space authority denied access")]
    AccessDenied,
    #[error("the Space authority refused credential acquisition with HTTP {0}")]
    Refused(StatusCode),
    #[error("the Space authority refused the writer listing")]
    ReadRefused,
    #[error(transparent)]
    Pds(#[from] PdsError),
    #[error("the PDS could not issue a delegation")]
    PdsDelegation(PdsError),
}

enum ReadConsent {
    Covering,
    Exact,
    ExactReader,
}

struct Authority {
    origin: Url,
    key: KeyData,
}

/// The exact known-host authority and the AppView's own PDS client.
pub struct Client<'a> {
    pds: &'a PdsClient,
    resolver: &'a dyn IdentityResolver,
    hosted_origin: Url,
    instance: Arc<()>,
}

impl fmt::Debug for Client<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrivateSpaceClient").finish_non_exhaustive()
    }
}

/// An in-process sync capability, not a reader's permission to serve bytes.
/// The token and private key never pass to the caller.
pub struct MemberCredential {
    instance: Arc<()>,
    session: SessionRef,
    member: String,
    space: SpaceUri,
    authority: Authority,
    grant: SpaceCredentialGrant,
    grant_generation: i64,
}

impl fmt::Debug for MemberCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemberCredential").finish_non_exhaustive()
    }
}

impl<'pds> Client<'pds> {
    /// `hosted_origin` is operator configuration, never a request parameter.
    pub fn new(pds: &'pds PdsClient, resolver: &'pds dyn IdentityResolver, hosted_origin: &str) -> Result<Self, Error> {
        let hosted_origin = origin(pds.private_space_fetcher(), hosted_origin).ok_or(Error::Authority)?;
        Ok(Self {
            pds,
            resolver,
            hosted_origin,
            instance: Arc::new(()),
        })
    }

    /// Exchange two independently signed assertions for one ephemeral credential.
    /// The caller must pass the already-known World's bare DID and Space URI.
    pub async fn acquire(&self, session: &SessionRef, world: &str, space: &str) -> Result<MemberCredential, Error> {
        self.acquire_checked(session, world, space, ReadConsent::Covering).await
    }

    async fn acquire_checked(
        &self,
        session: &SessionRef,
        world: &str,
        space: &str,
        consent: ReadConsent,
    ) -> Result<MemberCredential, Error> {
        let space = known_space(world, space)?;
        let sponsor = self.pds.space_read_grant(session, &space).await?;
        if matches!(consent, ReadConsent::Exact | ReadConsent::ExactReader) {
            sponsor.require_exact_read()?;
        }
        if sponsor.did() == world {
            return Err(Error::Sponsor);
        }
        let authority = self.authority(world).await?;
        let member = self.resolve(sponsor.did()).await?;
        if is_tenor(&member) {
            return Err(Error::Sponsor);
        }
        let pds = service(&member, PDS_SERVICE, "AtprotoPersonalDataServer")
            .and_then(|endpoint| origin(self.fetcher(), endpoint));
        if pds.is_none() || pds != origin(self.fetcher(), sponsor.pds()) || pds.as_ref() == Some(&authority.origin) {
            return Err(Error::Sponsor);
        }
        let key = signing_key(&member).ok_or(Error::Sponsor)?;
        let delegation = sponsor.delegate().await.map_err(Error::PdsDelegation)?;
        verify_delegation(&delegation, sponsor.did(), &space, &key)?;
        if matches!(consent, ReadConsent::ExactReader)
            && !self
                .pds
                .exact_reader_grant_is_current(session, sponsor.did(), &space, sponsor.generation())
                .await?
        {
            return Err(Error::Binding);
        }
        let grant = self.exchange(&space, &authority, &delegation).await?;
        self.pds.check_live_space_grant(session, sponsor.did(), &space).await?;
        let grant_generation = sponsor.generation();
        Ok(MemberCredential {
            instance: Arc::clone(&self.instance),
            session: *session,
            member: member.id,
            space,
            authority,
            grant,
            grant_generation,
        })
    }

    /// Read one writer page from the bound authority, with a still-live sponsor.
    /// This does not authorize emitting private bytes to a browser. Local sign-out
    /// stops this client from using the credential, not remote copies of a key.
    pub async fn list_writers(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        credential: &MemberCredential,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<WriterPage, Error> {
        let (authority, _) = self.bound_authority(session, space, credential).await?;
        let fetcher = self.fetcher();
        let mut access = SpaceAccess::credential(fetcher.client(), authority.origin.as_str(), &credential.grant);
        access.limits.max_response_bytes = fetcher.max_response_bytes();
        atproto_space_client::list_writers(access, space, cursor, limit)
            .await
            .map_err(|error| match error {
                atproto_space_client::SpaceClientError::Refused { .. } => Error::ReadRefused,
                _ => Error::Unavailable,
            })
    }

    /// Verify a complete repo in the intended members-scene generation.
    /// `expected` must come from an authority observation. STAR proves the
    /// repo contents, not the generation or the right to serve those bytes.
    pub async fn snapshot(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
        expected: &SpaceGeneration,
        author: &str,
    ) -> Result<VerifiedSceneRepo, snapshot::Error> {
        self.snapshot_with_source(session, credential, expected, author)
            .await
            .map(|(snapshot, _)| snapshot)
    }

    async fn snapshot_with_source(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
        expected: &SpaceGeneration,
        author: &str,
    ) -> Result<(VerifiedSceneRepo, RepoHost), snapshot::Error> {
        tokio::time::timeout(
            snapshot::DEADLINE,
            self.snapshot_before_deadline(session, credential, expected, author),
        )
        .await
        .map_err(|_| snapshot::Error::Deadline)?
    }

    async fn snapshot_before_deadline(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
        expected: &SpaceGeneration,
        author: &str,
    ) -> Result<(VerifiedSceneRepo, RepoHost), snapshot::Error> {
        if expected.space.kind != MEMBERS_SCENE {
            return Err(snapshot::Error::Audience);
        }
        let space = known_space(&expected.space.authority, &expected.space.space_ref())?;
        let host = self.repo_host(session, credential, &space, author).await?;
        let snapshot = snapshot::fetch(self.fetcher(), &host, &space, expected, &credential.grant).await?;
        if !live(credential.grant.claims.iat, credential.grant.claims.exp) {
            return Err(Error::Binding.into());
        }
        self.pds
            .check_live_space_grant(session, &credential.member, &space)
            .await
            .map_err(Error::from)?;
        Ok((snapshot, host))
    }

    async fn repo_host(
        &self,
        session: &SessionRef,
        credential: &MemberCredential,
        space: &SpaceUri,
        repo: &str,
    ) -> Result<RepoHost, snapshot::Error> {
        if atproto_lexicon::validation::syntax::validate_did(repo).is_err() {
            return Err(snapshot::Error::Audience);
        }
        let (authority, world) = self.bound_authority(session, space, credential).await?;
        let (document, endpoint) = if repo == space.space_did {
            (world, authority.origin)
        } else {
            let document = self.resolve(repo).await.map_err(|_| snapshot::Error::Author)?;
            if is_tenor(&document) {
                return Err(snapshot::Error::Author);
            }
            let endpoint = service(&document, PDS_SERVICE, "AtprotoPersonalDataServer")
                .and_then(|endpoint| origin(self.fetcher(), endpoint))
                .filter(|endpoint| *endpoint != authority.origin)
                .ok_or(snapshot::Error::Author)?;
            (document, endpoint)
        };
        Ok(RepoHost {
            repo: repo.into(),
            endpoint,
            kem: kem_key(&document).ok_or(snapshot::Error::Author)?,
        })
    }

    async fn bound_authority(
        &self,
        session: &SessionRef,
        space: &SpaceUri,
        credential: &MemberCredential,
    ) -> Result<(Authority, Document), Error> {
        if !Arc::ptr_eq(&credential.instance, &self.instance)
            || credential.session != *session
            || &credential.space != space
            || !live(credential.grant.claims.iat, credential.grant.claims.exp)
        {
            return Err(Error::Binding);
        }
        let document = self.resolve(&space.space_did).await?;
        let authority = self.authority_from(&document)?;
        if authority.origin != credential.authority.origin
            || authority.key.key_type() != credential.authority.key.key_type()
            || authority.key.bytes() != credential.authority.key.bytes()
        {
            return Err(Error::Binding);
        }
        self.pds
            .check_live_space_grant(session, &credential.member, space)
            .await?;
        Ok((authority, document))
    }

    async fn exchange(
        &self,
        space: &SpaceUri,
        authority: &Authority,
        delegation: &str,
    ) -> Result<SpaceCredentialGrant, Error> {
        let binding = generate_key(KeyType::P256Private).map_err(|_| Error::Credential)?;
        let credential_key = to_public(&binding).map_err(|_| Error::Credential)?.to_string();
        let attestation = self.pds.attest_space(space)?;
        let body = json!({
            "space": space.to_string(), "delegationToken": delegation,
            "clientAttestation": attestation, "credentialKey": credential_key,
        });
        let fetcher = self.fetcher();
        let url = authority.origin.join(AUTHORIZE).map_err(|_| Error::Authority)?;
        fetcher.check_destination(&url).map_err(|_| Error::Authority)?;
        let response = xrpc_call_with_limits(
            fetcher.client(),
            &Auth::None,
            Method::POST,
            url.as_str(),
            Some(DpopBody::Json(&body)),
            &HeaderMap::new(),
            CallLimits {
                timeout: None,
                max_response_bytes: Some(fetcher.max_response_bytes()),
            },
        )
        .await
        .map_err(|_| Error::AuthorityTransport)?;
        if !response.status.is_success() {
            let code = response
                .body
                .as_ref()
                .and_then(|body| body.get("error"))
                .and_then(serde_json::Value::as_str);
            return Err(
                if response.status.is_client_error() && code.is_some_and(authority_denied) {
                    Error::AccessDenied
                } else {
                    Error::Refused(response.status)
                },
            );
        }
        let Minted { credential } =
            serde_json::from_value(response.body.ok_or(Error::Credential)?).map_err(|_| Error::Credential)?;
        verify_minted(credential, binding, self.pds.client_id(), space, &authority.key)
    }

    async fn authority(&self, world: &str) -> Result<Authority, Error> {
        self.authority_from(&self.resolve(world).await?)
    }

    fn authority_from(&self, document: &Document) -> Result<Authority, Error> {
        for (fragment, kind) in [
            (PDS_SERVICE, "AtprotoPersonalDataServer"),
            (TENOR_SERVICE, "MotetTenor"),
        ] {
            let endpoint = service(document, fragment, kind).and_then(|endpoint| origin(self.fetcher(), endpoint));
            if endpoint.as_ref() != Some(&self.hosted_origin) {
                return Err(Error::Authority);
            }
        }
        let key = signing_key(document).ok_or(Error::Authority)?;
        Ok(Authority {
            origin: self.hosted_origin.clone(),
            key,
        })
    }

    async fn resolve(&self, did: &str) -> Result<Document, Error> {
        let document = self.resolver.resolve(did).await.map_err(|_| Error::Unavailable)?;
        if document.id != did {
            return Err(Error::Authority);
        }
        Ok(document)
    }

    fn fetcher(&self) -> &Fetcher {
        self.pds.private_space_fetcher()
    }
}

fn authority_denied(code: &str) -> bool {
    matches!(
        code,
        "AccountNotAuthorized" | "AppNotAuthorized" | "CredentialRevoked" | "SpaceNotFound" | "SpaceDeleted"
    )
}

#[derive(Deserialize)]
struct Minted {
    credential: String,
}

fn known_space(world: &str, raw: &str) -> Result<SpaceUri, Error> {
    let space: SpaceUri = raw.parse().map_err(|_| Error::Space)?;
    if space.space_did != world || space.to_string() != raw || !world.starts_with("did:plc:") {
        return Err(Error::Space);
    }
    let key = space.space_key.as_str();
    match space.space_type.as_str() {
        MEMBERS if key == "self" => Ok(space),
        MEMBERS_SCENE if Tid::decode(key).is_ok() => Ok(space),
        _ => Err(Error::Space),
    }
}

fn is_tenor(document: &Document) -> bool {
    document
        .service
        .iter()
        .any(|entry| names_service(document, &entry.id, TENOR_SERVICE))
}

fn names_service(document: &Document, id: &str, fragment: &str) -> bool {
    id == fragment || id.strip_prefix(document.id.as_str()) == Some(fragment)
}

fn service<'doc>(document: &'doc Document, fragment: &str, kind: &str) -> Option<&'doc str> {
    let mut entries = document
        .service
        .iter()
        .filter(|entry| names_service(document, &entry.id, fragment));
    let entry = entries.next()?;
    if entries.next().is_some() || entry.r#type.as_str() != Some(kind) {
        return None;
    }
    entry.service_endpoint.as_uri()
}

fn signing_key(document: &Document) -> Option<KeyData> {
    let key = identify_key(document.verification_method_multibase("atproto")?).ok()?;
    matches!(key.key_type(), KeyType::K256Public | KeyType::P256Public).then_some(key)
}

fn kem_key(document: &Document) -> Option<KeyData> {
    let mut matching = document.verification_method.iter().filter(|method| {
        let id = match method {
            VerificationMethod::Multikey { id, .. } => Some(id.as_str()),
            VerificationMethod::Other { extra } => extra.get("id").and_then(serde_json::Value::as_str),
        };
        id.is_some_and(|id| names_service(document, id, "#atproto_kem"))
    });
    let method = matching.next()?;
    if matching.next().is_some()
        || matches!(method, VerificationMethod::Multikey { controller, .. } if controller != &document.id)
    {
        return None;
    }
    kem_key_from_document(document).ok()
}

fn origin(fetcher: &Fetcher, endpoint: &str) -> Option<Url> {
    let url = validate_endpoint(fetcher, endpoint).ok()?;
    (url.path() == "/").then_some(url)
}

pub(crate) fn verify_delegation(token: &str, member: &str, space: &SpaceUri, key: &KeyData) -> Result<(), Error> {
    let claims = verify_delegation_token(token, &space.space_did, space, key).map_err(|_| Error::Delegation)?;
    if claims.iss != member
        || !live(claims.iat, claims.exp)
        || claims.exp.saturating_sub(claims.iat) > DELEGATION_TOKEN_TTL_SECS
    {
        return Err(Error::Delegation);
    }
    Ok(())
}

fn verify_minted(
    token: String,
    binding: KeyData,
    client_id: &str,
    space: &SpaceUri,
    key: &KeyData,
) -> Result<SpaceCredentialGrant, Error> {
    let claims = verify_space_credential(&token, &space.space_did, space, key).map_err(|_| Error::Credential)?;
    if !live(claims.iat, claims.exp) || claims.client_id.as_deref() != Some(client_id) {
        return Err(Error::Credential);
    }
    SpaceCredentialGrant::from_parts(token, binding).map_err(|_| Error::Credential)
}

fn live(iat: u64, exp: u64) -> bool {
    u64::try_from(Utc::now().timestamp())
        .is_ok_and(|now| iat <= now.saturating_add(CLOCK_SKEW_SECS) && exp > iat && exp > now)
}

#[cfg(test)]
#[path = "credential_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "reader_tests.rs"]
mod reader_tests;
