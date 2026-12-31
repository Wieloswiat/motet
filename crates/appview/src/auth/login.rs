//! Confidential OAuth sign-in against a person's PDS or entryway.
//!
//! Adapted from the tenor's former OAuth client, itself adapted from
//! `atproto-pds/src/oauth/delegation/{flow,identity}.rs` (MIT), atproto-crates
//! revision `09a868cdde938c789326f1db16ffc30bbf38c15e`.
//! The caller seals pending state, binds it to the browser, and consumes it once.

use std::fmt;
use std::sync::Arc;

use atproto_identity::key::{KeyData, KeyType, generate_key};
use atproto_identity::model::Document;
use atproto_identity::resolve::{HickoryDnsResolver, InputType, parse_input, resolve_handle};
use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_oauth::errors::OAuthClientError;
use atproto_oauth::resources::{
    AuthorizationServer, OAuthProtectedResource, oauth_protected_resource, validate_authorization_server,
};
use atproto_oauth::scopes::{RepoAction, ScopesSet};
use atproto_oauth::workflow::{OAuthClient, ParResponse, TokenResponse, bind_token_subject, generate_state};
use chrono::Utc;
use motet_net::Fetcher;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use super::pds::{Grant, authorization_call};

/// Permissions requested on ordinary sign-in and signup.
pub const SCOPE: &str = concat!(
    "atproto ",
    "repo:at.motet.pilot.post ",
    "repo:at.motet.pilot.profile ",
    "repo:at.motet.pilot.character ",
    "repo:at.motet.pilot.theme ",
    "blob:image/jpeg ",
    "rpc:at.motet.pilot.tenor.reserveWorld?aud=* ",
    "rpc:at.motet.pilot.tenor.createWorld?aud=* ",
    "rpc:at.motet.pilot.play.openScene?aud=* ",
    "rpc:at.motet.pilot.play.setSceneCast?aud=* ",
    "rpc:at.motet.pilot.play.closeScene?aud=* ",
    "rpc:at.motet.pilot.play.getSceneControls?aud=* ",
    "rpc:at.motet.pilot.play.membership?aud=* ",
    "rpc:at.motet.pilot.play.worldModeration?aud=* ",
    "rpc:at.motet.pilot.play.campaign?aud=* ",
    "rpc:at.motet.pilot.play.sceneTools?aud=* ",
    "rpc:at.motet.pilot.play.gmRoles?aud=* ",
    "rpc:at.motet.pilot.play.manageCharacter?aud=* ",
    "rpc:at.motet.pilot.play.characterReview?aud=* ",
    "rpc:at.motet.pilot.play.memberActivity?aud=* ",
    "rpc:at.motet.pilot.play.memberSceneEdit?aud=* ",
    "rpc:at.motet.pilot.play.memberCharacters?aud=* ",
    "rpc:at.motet.pilot.play.memberAway?aud=* ",
    "rpc:at.motet.pilot.play.memberLore?aud=* ",
    "rpc:at.motet.pilot.play.memberOverview?aud=* ",
    "rpc:at.motet.pilot.play.memberTurn?aud=* ",
    "rpc:at.motet.pilot.play.away?aud=* ",
    "rpc:at.motet.pilot.play.sceneTurn?aud=* ",
    "rpc:at.motet.pilot.play.manageWorld?aud=* ",
    "rpc:at.motet.pilot.play.convertWorld?aud=* ",
    "rpc:at.motet.pilot.play.rosterConsent?aud=* ",
    "rpc:at.motet.pilot.play.deleteWorld?aud=* ",
    "rpc:at.motet.pilot.play.editLore?aud=* ",
    "rpc:at.motet.pilot.play.applications?aud=* ",
    "rpc:at.motet.pilot.play.listActivity?aud=* ",
    "rpc:at.motet.pilot.play.listMemberWorlds?aud=* ",
    "rpc:at.motet.pilot.play.submitAdmission?aud=*",
);

const REQUIRED_REPOS: [&str; 3] = [
    "at.motet.pilot.post",
    "at.motet.pilot.profile",
    "at.motet.pilot.character",
];

// Check optional methods on use: refreshing an older grant cannot add permissions.
const REQUIRED_METHODS: [&str; 6] = [
    "at.motet.pilot.tenor.reserveWorld",
    "at.motet.pilot.tenor.createWorld",
    "at.motet.pilot.play.openScene",
    "at.motet.pilot.play.setSceneCast",
    "at.motet.pilot.play.closeScene",
    "at.motet.pilot.play.submitAdmission",
];

// A private approval replaces the whole grant. Carry forward only permissions
// from ordinary login, never an earlier private action or Space. Optional
// permissions such as portrait upload need a separate login or renewal to add.
pub(super) fn replacement_scope(current: &str, private: &str) -> String {
    let mut scope = String::with_capacity(SCOPE.len() + 1 + private.len());
    for permission in SCOPE.split_ascii_whitespace() {
        let required = permission == "atproto"
            || permission
                .strip_prefix("repo:")
                .is_some_and(|collection| REQUIRED_REPOS.contains(&collection))
            || permission
                .strip_prefix("rpc:")
                .and_then(|rpc| rpc.strip_suffix("?aud=*"))
                .is_some_and(|method| REQUIRED_METHODS.contains(&method));
        if required || current.split_ascii_whitespace().any(|token| token == permission) {
            scope.push_str(permission);
            scope.push(' ');
        }
    }
    scope.push_str(private);
    scope
}

const LOGIN_SECONDS: i64 = 600;
const MAX_METADATA_BYTES: usize = 256 * 1024;

/// A refusal or local failure without peer-supplied error bodies.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the OAuth client is unavailable")]
    Internal,
}

/// Configuration shared by sign-in requests. The signing key never leaves the server.
pub struct Client {
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
    dns: HickoryDnsResolver,
    oauth: OAuthClient,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthLoginClient").finish_non_exhaustive()
    }
}

/// The authorization redirect and the state the caller must seal before redirecting.
pub struct Started {
    pub location: String,
    pub state: String,
    pub pending: Pending,
}

impl fmt::Debug for Started {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Started").finish_non_exhaustive()
    }
}

/// Seal this whole value: the verifier and `DPoP` private key are credentials.
#[derive(Serialize, Deserialize)]
pub struct Pending {
    expected_did: Option<String>,
    handle: Option<String>,
    pds: Option<String>,
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    pushed_authorization_request_endpoint: String,
    revocation_endpoint: Option<String>,
    state: String,
    pkce_verifier: String,
    dpop_private_key: Vec<u8>,
    created_at: i64,
}

impl Pending {
    pub(super) fn matches_callback(&self, state: &str, issuer: &str) -> bool {
        self.state == state && self.issuer == issuer
    }
}

impl fmt::Debug for Pending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pending").finish_non_exhaustive()
    }
}

// The SDK discards the optional revocation endpoint. Read it alongside the
// SDK's metadata so the same validated document pins all credential targets.
#[derive(Deserialize)]
struct Metadata {
    #[serde(flatten)]
    server: AuthorizationServer,
    revocation_endpoint: Option<String>,
}

pub(super) enum Start<'a> {
    SignIn(&'a str),
    Renew(&'a str),
    SignUp(&'a str),
    Reconsent {
        did: &'a str,
        pds: &'a str,
        issuer: &'a str,
        scope: &'a str,
        redirect_uri: &'a str,
        state_prefix: &'a str,
    },
}

impl Client {
    #[must_use]
    pub fn new(
        fetcher: Fetcher,
        resolver: Arc<dyn IdentityResolver>,
        client_id: String,
        redirect_uri: String,
        signing_key: Arc<KeyData>,
    ) -> Self {
        Self {
            fetcher,
            resolver,
            dns: HickoryDnsResolver::create_resolver(&[]),
            oauth: OAuthClient {
                redirect_uri,
                client_id,
                private_signing_key_data: Arc::unwrap_or_clone(signing_key),
            },
        }
    }

    /// Sign in against an account or PDS, or sign up at the configured provider.
    pub(super) async fn start(&self, target: Start<'_>) -> Result<Started, Error> {
        let (expected_did, handle, pds, metadata) = match target {
            Start::SignIn(identifier) | Start::Renew(identifier) => {
                let (did, handle, pds) = self.sign_in_pds(identifier.trim()).await?;
                let metadata = self.discover(&pds).await?;
                (did, handle, Some(pds), metadata)
            }
            Start::SignUp(server) => {
                let (pds, metadata) = self.discover_signup(server).await?;
                (None, None, pds, metadata)
            }
            Start::Reconsent { did, pds, issuer, .. } => {
                let metadata = self.reconsent_server(did, pds, issuer).await?;
                (Some(did.to_owned()), None, Some(pds.to_owned()), metadata)
            }
        };
        let (pkce_verifier, code_challenge) = atproto_oauth::pkce::generate();
        let state = match target {
            Start::Reconsent { state_prefix, .. } => format!("{state_prefix}{}", generate_state()),
            Start::SignIn(_) | Start::SignUp(_) | Start::Renew(_) => generate_state(),
        };
        let private_dpop_key = generate_key(KeyType::P256Private).map_err(|_| Error::Internal)?;
        let (scope, redirect_uri) = match target {
            Start::Reconsent {
                scope, redirect_uri, ..
            } => (scope, redirect_uri),
            Start::SignIn(_) | Start::SignUp(_) | Start::Renew(_) => (SCOPE, &*self.oauth.redirect_uri),
        };
        let form = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("response_type", "code")
                .append_pair("code_challenge", &code_challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("client_id", &self.oauth.client_id)
                .append_pair("state", &state)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("scope", scope);
            if let Some(hint) = handle.as_deref().or(expected_did.as_deref()) {
                form.append_pair("login_hint", hint);
            }
            match target {
                Start::SignIn(_) => {}
                Start::SignUp(_) => {
                    form.append_pair("prompt", "create");
                }
                Start::Reconsent { .. } | Start::Renew(_) => {
                    form.append_pair("prompt", "consent");
                }
            }
            form.finish()
        };
        let par: ParResponse = oauth_response(
            authorization_call(
                &self.fetcher,
                &private_dpop_key,
                &metadata.server.pushed_authorization_request_endpoint,
                &self.oauth,
                &metadata.server.issuer,
                &form,
            )
            .await
            .map_err(|_| Error::Invalid("the authorization server could not complete login"))?,
        )?;
        if par.request_uri.is_empty() || par.expires_in == 0 {
            return Err(Error::Invalid("the authorization request was refused"));
        }

        let mut location = Url::parse(&metadata.server.authorization_endpoint)
            .map_err(|_| Error::Invalid("the authorization endpoint is invalid"))?;
        location
            .query_pairs_mut()
            .append_pair("client_id", &self.oauth.client_id)
            .append_pair("request_uri", &par.request_uri);
        let KeyData(_, dpop_private_key) = private_dpop_key;
        Ok(Started {
            location: location.into(),
            state: state.clone(),
            pending: Pending {
                expected_did,
                handle,
                pds,
                issuer: metadata.server.issuer,
                authorization_endpoint: metadata.server.authorization_endpoint,
                token_endpoint: metadata.server.token_endpoint,
                pushed_authorization_request_endpoint: metadata.server.pushed_authorization_request_endpoint,
                revocation_endpoint: metadata.revocation_endpoint,
                state,
                pkce_verifier,
                dpop_private_key,
                created_at: Utc::now().timestamp(),
            },
        })
    }

    /// Complete a browser-bound, already consumed pending request.
    pub async fn finish(&self, pending: Pending, code: &str, state: &str, issuer: &str) -> Result<Grant, Error> {
        self.finish_at(pending, code, state, issuer, &self.oauth.redirect_uri)
            .await
    }

    pub(super) async fn finish_at(
        &self,
        mut pending: Pending,
        code: &str,
        state: &str,
        issuer: &str,
        redirect_uri: &str,
    ) -> Result<Grant, Error> {
        let now = Utc::now().timestamp();
        if !pending.matches_callback(state, issuer)
            || code.is_empty()
            || now < pending.created_at
            || now >= pending.created_at.saturating_add(LOGIN_SECONDS)
        {
            return Err(Error::Invalid("the callback does not match this login"));
        }

        // The code and verifier must go only to the server and endpoints that
        // received PAR, even if the PDS changes its metadata during login.
        let metadata = self.authorization_server(&pending.issuer).await?;
        if !matches_pending(&metadata, &pending) {
            return Err(Error::Invalid("the authorization endpoints changed during login"));
        }
        let private_dpop_key = KeyData::new(KeyType::P256Private, std::mem::take(&mut pending.dpop_private_key));
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.oauth.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("code_verifier", &pending.pkce_verifier)
            .finish();
        let exchange_started_at = Utc::now().timestamp();
        let token: TokenResponse = oauth_response(
            authorization_call(
                &self.fetcher,
                &private_dpop_key,
                &pending.token_endpoint,
                &self.oauth,
                &pending.issuer,
                &form,
            )
            .await
            .map_err(|_| Error::Invalid("the authorization server could not complete login"))?,
        )?;
        if let Some(expected) = pending.expected_did.as_deref() {
            bind_token_subject(expected, &token).map_err(oauth_error)?;
        }
        let expires_at = exchange_started_at
            .checked_add(i64::from(token.expires_in))
            .ok_or(Error::Internal)?;
        if !token.token_type.eq_ignore_ascii_case("dpop")
            || token.access_token.is_empty()
            || token.expires_in == 0
            || !has_required_scope(&token.scope)
        {
            return Err(Error::Invalid("the authorization server returned an unusable grant"));
        }
        let refresh_token = token
            .refresh_token
            .filter(|token| !token.is_empty())
            .ok_or(Error::Invalid("the authorization server returned an unusable grant"))?;
        let did = token
            .sub
            .ok_or(Error::Invalid("the authorization server returned no subject"))?;
        let document = self.document(&did).await?;
        confirm_handle(&document, pending.handle.as_deref())?;
        let pds = pds_endpoint(&self.fetcher, &document)?;
        let selected = pending.pds.as_deref();
        if pending.expected_did.is_some() && selected != Some(pds) {
            return Err(Error::Invalid("the identity authority changed during login"));
        }

        // A signup entryway is not a resource server. The subject's PDS must
        // still endorse the issuer; so must any other PDS selected at the start.
        for resource in selected.filter(|selected| *selected != pds).into_iter().chain([pds]) {
            if !matches_pending(&self.discover(resource).await?, &pending) {
                return Err(Error::Invalid("the identity authority changed during login"));
            }
        }
        let handle = self.verified_handle(&document).await?;
        if let Some(expected) = pending.handle.as_deref()
            && !expected.eq_ignore_ascii_case(&handle)
        {
            let resolved = self.resolve_account_handle(expected).await?;
            if resolved != did {
                return Err(Error::Invalid("the handle no longer identifies this account"));
            }
        }
        if expires_at <= Utc::now().timestamp() {
            return Err(Error::Invalid("the authorization server returned an expired grant"));
        }
        let KeyData(_, dpop_private_key) = private_dpop_key;
        Ok(Grant {
            did,
            handle,
            pds: pds.to_owned(),
            issuer: pending.issuer,
            token_endpoint: pending.token_endpoint,
            revocation_endpoint: pending.revocation_endpoint,
            access_token: token.access_token,
            refresh_token,
            expires_at,
            scope: token.scope,
            dpop_private_key,
        })
    }

    pub(super) async fn reconsent_signing_key(&self, did: &str, pds: &str) -> Result<KeyData, Error> {
        let document = self.document(did).await?;
        // This verifies a direct Space delegation from the pinned PDS, not an OAuth endpoint.
        if named_pds(&document) != Some(pds) {
            return Err(Error::Invalid("the account's PDS has changed"));
        }
        super::pds::validate_endpoint(&self.fetcher, pds)
            .map_err(|_| Error::Invalid("the PDS endpoint is not permitted"))?;
        document
            .verification_method_multibase("atproto")
            .and_then(|key| atproto_identity::key::identify_key(key).ok())
            .filter(|key| matches!(key.key_type(), KeyType::K256Public | KeyType::P256Public))
            .ok_or(Error::Invalid("the account has no compatible signing key"))
    }

    pub(super) async fn verified_account_handle(&self, did: &str) -> Option<String> {
        let document = self.document(did).await.ok()?;
        self.verified_handle(&document).await.ok()
    }

    pub(super) async fn public_pds(&self, did: &str) -> Result<String, Error> {
        let document = self.document(did).await?;
        pds_endpoint(&self.fetcher, &document).map(str::to_owned)
    }

    pub(super) async fn document(&self, did: &str) -> Result<Document, Error> {
        match parse_input(did) {
            Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == did => {}
            _ => return Err(Error::Invalid("the authenticated subject is not a supported DID")),
        }
        let document = self
            .resolver
            .resolve(did)
            .await
            .map_err(|_| Error::Invalid("the identity could not be resolved"))?;
        if document.id != did {
            return Err(Error::Invalid("the resolved document belongs to another identity"));
        }
        Ok(document)
    }

    async fn verified_handle(&self, document: &Document) -> Result<String, Error> {
        let claimed = document
            .handles()
            .ok_or(Error::Invalid("the identity does not claim a handle"))?;
        let handle = match parse_input(claimed) {
            Ok(InputType::Handle(handle)) if handle.eq_ignore_ascii_case(claimed) => handle,
            _ => return Err(Error::Invalid("the identity claims an invalid handle")),
        };
        let resolved = self.resolve_account_handle(&handle).await?;
        if resolved != document.id {
            return Err(Error::Invalid("the handle does not identify this account"));
        }
        Ok(handle)
    }

    async fn resolve_account_handle(&self, handle: &str) -> Result<String, Error> {
        // The SDK also queries DNS, but its HTTP half always uses this host.
        permitted_endpoint(&self.fetcher, &format!("https://{handle}"))?;
        resolve_handle(self.fetcher.client(), &self.dns, handle)
            .await
            .map_err(|_| Error::Invalid("the handle could not be resolved"))
    }

    async fn sign_in_pds(&self, identifier: &str) -> Result<(Option<String>, Option<String>, String), Error> {
        if identifier
            .split_once("://")
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        {
            let pds = permitted_endpoint(&self.fetcher, identifier)?;
            return Ok((None, None, pds.as_str().trim_end_matches('/').to_owned()));
        }
        let (did, handle, pds) = self.resolve_player(identifier).await?;
        Ok((Some(did), handle, pds))
    }

    // Unlike sign-in, a player lookup cannot start at a PDS or entryway URL.
    pub(super) async fn resolve_player(&self, identifier: &str) -> Result<(String, Option<String>, String), Error> {
        let (did, handle) =
            match parse_input(identifier).map_err(|_| Error::Invalid("enter a valid handle, DID or PDS URL"))? {
                InputType::Handle(handle) => {
                    let did = self.resolve_account_handle(&handle).await?;
                    (did, Some(handle))
                }
                InputType::Plc(did) | InputType::Web(did) => (did, None),
            };
        let document = self.document(&did).await?;
        confirm_handle(&document, handle.as_deref())?;
        let pds = pds_endpoint(&self.fetcher, &document)?.to_owned();
        Ok((did, handle, pds))
    }

    async fn reconsent_server(&self, did: &str, pds: &str, issuer: &str) -> Result<Metadata, Error> {
        let document = self.document(did).await?;
        if pds_endpoint(&self.fetcher, &document)? != pds {
            return Err(Error::Invalid("the account's PDS has changed"));
        }
        let metadata = self.discover(pds).await?;
        if metadata.server.issuer != issuer {
            return Err(Error::Invalid("the account's authorization issuer has changed"));
        }
        Ok(metadata)
    }

    async fn discover(&self, pds: &str) -> Result<Metadata, Error> {
        permitted_endpoint(&self.fetcher, pds)?;
        let resource = oauth_protected_resource(self.fetcher.client(), pds)
            .await
            .map_err(oauth_error)?;
        self.authorization_server(resource_issuer(&resource)?).await
    }

    async fn discover_signup(&self, server: &str) -> Result<(Option<String>, Metadata), Error> {
        let url = permitted_endpoint(&self.fetcher, server)?;
        let server = url.as_str().trim_end_matches('/');
        let resource = oauth_protected_resource(self.fetcher.client(), server).await;
        match signup_resource(resource, &url)? {
            Some(resource) => Ok((
                Some(server.to_owned()),
                self.authorization_server(resource_issuer(&resource)?).await?,
            )),
            None => Ok((None, self.authorization_server(server).await?)),
        }
    }

    async fn authorization_server(&self, issuer: &str) -> Result<Metadata, Error> {
        permitted_endpoint(&self.fetcher, issuer)?;
        let url = format!("{issuer}/.well-known/oauth-authorization-server");
        let body = self
            .fetcher
            .get_bytes(&url)
            .await
            .map_err(|_| Error::Invalid("the authorization server could not be discovered"))?;
        if body.len() > MAX_METADATA_BYTES {
            return Err(Error::Invalid("the authorization server metadata is too large"));
        }
        let metadata: Metadata = serde_json::from_slice(&body)
            .map_err(|_| Error::Invalid("the authorization server metadata is invalid"))?;
        validate_authorization_server(&metadata.server, issuer).map_err(oauth_error)?;
        for endpoint in [
            metadata.server.authorization_endpoint.as_str(),
            metadata.server.token_endpoint.as_str(),
            metadata.server.pushed_authorization_request_endpoint.as_str(),
        ] {
            permitted_endpoint(&self.fetcher, endpoint)?;
        }
        if let Some(endpoint) = &metadata.revocation_endpoint {
            permitted_endpoint(&self.fetcher, endpoint)?;
        }
        Ok(metadata)
    }
}

fn resource_issuer(resource: &OAuthProtectedResource) -> Result<&str, Error> {
    resource
        .authorization_servers
        .first()
        .map(String::as_str)
        .ok_or(Error::Invalid("the PDS names no authorization server"))
}

fn signup_resource(
    resource: Result<OAuthProtectedResource, OAuthClientError>,
    server: &Url,
) -> Result<Option<OAuthProtectedResource>, Error> {
    match resource {
        Ok(resource) => Ok(Some(resource)),
        // A configured signup origin can be an issuer with no resource endpoint.
        // Invalid metadata and other failures are not evidence of an entryway.
        Err(OAuthClientError::ServerRefused { status: 404, .. }) if server.path() == "/" => Ok(None),
        Err(error) => Err(oauth_error(error)),
    }
}

fn permitted_endpoint(fetcher: &Fetcher, endpoint: &str) -> Result<Url, Error> {
    validate_service_endpoint(endpoint).map_err(|_| Error::Invalid("an OAuth endpoint URL is not permitted"))?;
    let url = Url::parse(endpoint).map_err(|_| Error::Invalid("an OAuth endpoint URL is not permitted"))?;
    fetcher
        .check_destination(&url)
        .map_err(|_| Error::Invalid("an OAuth endpoint URL is not permitted"))?;
    Ok(url)
}

// Account operations and OAuth must agree on one service, even when a DID
// document uses both relative and absolute service IDs.
pub(super) fn named_pds(document: &Document) -> Option<&str> {
    let mut matching = document.service.iter().filter(|service| {
        service.id == "#atproto_pds" || service.id.strip_prefix(document.id.as_str()) == Some("#atproto_pds")
    });
    let service = matching.next()?;
    if matching.next().is_some() || service.r#type.as_str() != Some("AtprotoPersonalDataServer") {
        return None;
    }
    service.service_endpoint.as_uri()
}

fn pds_endpoint<'a>(fetcher: &Fetcher, document: &'a Document) -> Result<&'a str, Error> {
    let pds = named_pds(document).ok_or(Error::Invalid("the identity names no unique PDS"))?;
    permitted_endpoint(fetcher, pds)?;
    Ok(pds)
}

fn confirm_handle(document: &Document, handle: Option<&str>) -> Result<(), Error> {
    if handle.is_some_and(|handle| !document.confirms_handle(handle)) {
        return Err(Error::Invalid("the identity does not claim the resolved handle"));
    }
    Ok(())
}

fn matches_pending(metadata: &Metadata, pending: &Pending) -> bool {
    metadata.server.issuer == pending.issuer
        && metadata.server.authorization_endpoint == pending.authorization_endpoint
        && metadata.server.token_endpoint == pending.token_endpoint
        && metadata.server.pushed_authorization_request_endpoint == pending.pushed_authorization_request_endpoint
        && metadata.revocation_endpoint == pending.revocation_endpoint
}

pub(super) fn has_required_scope(scope: &str) -> bool {
    if !scope.split_ascii_whitespace().any(|item| item == "atproto") {
        return false;
    }
    let granted = ScopesSet::from_scope_string(scope);
    REQUIRED_REPOS
        .into_iter()
        .all(|collection| allows_repo(scope, collection))
        && REQUIRED_METHODS
            .into_iter()
            .all(|method| granted.allows_rpc(method, "*"))
}

pub(super) fn allows_repo(scope: &str, collection: &str) -> bool {
    let granted = ScopesSet::from_scope_string(scope);
    [RepoAction::Create, RepoAction::Update, RepoAction::Delete]
        .into_iter()
        .all(|action| granted.allows_repo(collection, &action))
}

fn oauth_response<T: DeserializeOwned>(response: atproto_client::client::XrpcResponse) -> Result<T, Error> {
    if !response.status.is_success() {
        return Err(Error::Invalid("the authorization server could not complete login"));
    }
    let body = response
        .body
        .ok_or(Error::Invalid("the authorization server returned an invalid response"))?;
    serde_json::from_value(body).map_err(|_| Error::Invalid("the authorization server returned an invalid response"))
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "map_err consumes the peer error; discard its secret-bearing details"
)]
fn oauth_error(error: OAuthClientError) -> Error {
    match error {
        OAuthClientError::JWTHeaderCreationFailed(_)
        | OAuthClientError::MintTokenFailed(_)
        | OAuthClientError::DpopTokenCreationFailed(_) => Error::Internal,
        _ => Error::Invalid("the authorization server could not complete login"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use motet_net::Policy;

    fn pending() -> Pending {
        Pending {
            expected_did: None,
            handle: None,
            pds: Some("https://pds.example.com".to_owned()),
            issuer: "https://issuer.example.com".to_owned(),
            authorization_endpoint: "https://issuer.example.com/authorize".to_owned(),
            token_endpoint: "https://issuer.example.com/token".to_owned(),
            pushed_authorization_request_endpoint: "https://issuer.example.com/par".to_owned(),
            revocation_endpoint: None,
            state: "expected-state".to_owned(),
            pkce_verifier: "verifier".to_owned(),
            dpop_private_key: Vec::new(),
            created_at: Utc::now().timestamp(),
        }
    }

    /// A missing resource endpoint can mean a signup entryway. A broken or
    /// conflicting resource document must not be reinterpreted as an entryway.
    #[tokio::test]
    async fn only_missing_resource_metadata_allows_signup_without_a_selected_pds() {
        use axum::extract::State;
        use axum::http::StatusCode;
        use axum::{Json, Router, routing::get};
        use serde_json::{Value, json};
        use std::sync::Mutex;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("test listener");
        let origin = format!("http://{}", listener.local_addr().expect("listener address"));
        let url = Url::parse(&origin).expect("test origin");
        let reply = Arc::new(Mutex::new((StatusCode::NOT_FOUND, Value::Null)));
        let router = Router::new()
            .route(
                "/.well-known/oauth-protected-resource",
                get(|State(reply): State<Arc<Mutex<(StatusCode, Value)>>>| async move {
                    let (status, body) = reply.lock().expect("test lock").clone();
                    (status, Json(body))
                }),
            )
            .with_state(Arc::clone(&reply));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.expect("test server") });
        let fetcher = Fetcher::new(Policy::default().allow_private()).expect("test fetcher");
        let discover = || async { signup_resource(oauth_protected_resource(fetcher.client(), &origin).await, &url) };
        assert!(discover().await.expect("an entryway need not be a PDS").is_none());

        for (status, body) in [
            (StatusCode::SERVICE_UNAVAILABLE, Value::Null),
            (StatusCode::OK, json!({"invalid": "metadata"})),
            (
                StatusCode::OK,
                json!({"resource": "https://another.example.com", "authorization_servers": ["https://issuer.example.com"]}),
            ),
            (
                StatusCode::OK,
                json!({"resource": origin, "authorization_servers": ["https://issuer.example.com", "https://another.example.com"]}),
            ),
        ] {
            *reply.lock().expect("test lock") = (status, body);
            assert!(
                discover().await.is_err(),
                "discovery must refuse an invalid PDS response"
            );
        }
        *reply.lock().expect("test lock") = (
            StatusCode::OK,
            json!({"resource": origin, "authorization_servers": ["https://issuer.example.com"]}),
        );
        assert!(discover().await.expect("valid PDS metadata").is_some());
        task.abort();
    }

    /// A substituted state or issuer must be rejected before any endpoint is contacted.
    #[tokio::test]
    async fn mismatched_callback_cannot_send_a_code_to_an_authorization_server() {
        let fetcher = Fetcher::new(Policy::default()).expect("the default network policy builds");
        let resolver = Arc::new(motet_net::identity::DidResolver::new(
            fetcher.clone(),
            "https://plc.example.com",
        ));
        let signing_key = Arc::new(generate_key(KeyType::P256Private).expect("the OS generates a signing key"));
        let client = Client::new(
            fetcher,
            resolver,
            "https://app.example.com/oauth/client-metadata.json".to_owned(),
            "https://app.example.com/oauth/callback".to_owned(),
            signing_key,
        );
        assert!(matches!(
            client
                .finish(pending(), "code", "other-state", "https://issuer.example.com")
                .await,
            Err(Error::Invalid("the callback does not match this login"))
        ));
        let entryway = Pending { pds: None, ..pending() };
        assert!(matches!(
            client
                .finish(entryway, "code", "expected-state", "https://other.example.com")
                .await,
            Err(Error::Invalid("the callback does not match this login"))
        ));
    }

    /// Repackaging equivalent grants must work, while a missing method must not
    /// leave a session that cannot perform the authorized World workflow.
    #[test]
    fn complete_permissions_accept_equivalent_scopes_but_refuse_a_missing_method() {
        let complete = concat!(
            "atproto ",
            "repo?collection=at.motet.pilot.post&collection=at.motet.pilot.profile",
            "&collection=at.motet.pilot.character&action=create&action=update&action=delete ",
            "rpc?lxm=at.motet.pilot.tenor.reserveWorld&lxm=at.motet.pilot.tenor.createWorld",
            "&lxm=at.motet.pilot.play.openScene&lxm=at.motet.pilot.play.setSceneCast",
            "&lxm=at.motet.pilot.play.closeScene&lxm=at.motet.pilot.play.getSceneControls",
            "&lxm=at.motet.pilot.play.submitAdmission&aud=*",
        );
        assert!(has_required_scope(complete));
        let legacy = complete.replace("&lxm=at.motet.pilot.play.getSceneControls", "");
        assert!(
            has_required_scope(&legacy),
            "discovery must not invalidate an existing write grant"
        );
        let incomplete = complete.replace("&lxm=at.motet.pilot.play.closeScene", "");
        assert!(!has_required_scope(&incomplete));
    }
}
