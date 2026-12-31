//! Confidential OAuth sign-in and browser sessions for the AppView.
//!
//! The browser holds only opaque, host-only cookies. OAuth grants and pending
//! PKCE/DPoP state are sealed outside PostgreSQL's trust boundary.

mod accounts;
pub(crate) use accounts::{browser_binding, matches_account};
mod inbox_email;
pub use inbox_email::check_inbox_email;
pub mod login;
pub mod pds;
mod players;
pub(crate) use players::valid_did as valid_player_did;
pub mod private_consent;
pub(crate) mod scene_continuation;
pub mod store;

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, ensure};
use atproto_identity::key::{KeyData, KeyType};
use atproto_identity::resolve::{InputType, parse_input};
use atproto_identity::traits::IdentityResolver;
use atproto_oauth::workflow::{OAuthClient, generate_state};
use axum::Json;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use motet_net::Fetcher;
use motet_xrpc::server::Authenticate;
use motet_xrpc::{Caller, XrpcError};

use crate::private_spaces::{continuation_wire, entry, read_wire};
use crate::writes::members_post;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use url::Url;

use self::pds::{Grant, PdsClient};
use self::store::{SessionRef, SessionStore};

const SESSION_COOKIE: &str = "__Host-motet_session";
const LOGIN_COOKIE: &str = "__Host-motet_login_current";
const LOGIN_SECONDS: i64 = 600;
const SESSION_DAYS: i64 = 30;

/// OAuth endpoints and server-side browser session authentication.
pub struct Server {
    origin: String,
    default_pds: String,
    client: login::Client,
    store: SessionStore,
    pool: PgPool,
    pds: PdsClient,
    jwks: Value,
    private_consent: Option<private_consent::Config>,
    member_scene_continuation: bool,
    players: players::Directory,
    mail: Option<Arc<dyn inbox_email::Mailer>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppviewOAuth")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Opens the independently provisioned signing and session-sealing keys.
    pub fn new(
        pool: PgPool,
        origin: String,
        default_pds: String,
        signing_key_file: &Path,
        session_key_file: &Path,
        fetcher: Fetcher,
        resolver: Arc<dyn IdentityResolver>,
    ) -> anyhow::Result<Arc<Self>> {
        let parsed = Url::parse(&origin).context("invalid AppView public origin")?;
        ensure!(
            parsed.scheme() == "https"
                && parsed.has_host()
                && parsed.port().is_none()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.path() == "/"
                && parsed.query().is_none()
                && parsed.fragment().is_none()
                && parsed.origin().ascii_serialization() == origin,
            "AppView public origin must be a canonical HTTPS origin without a port"
        );
        atproto_identity::validation::validate_service_endpoint(&origin)
            .context("AppView public origin must use a valid DNS hostname")?;
        let key_bytes = read_key(signing_key_file).context("OAuth signing key")?;
        let signing_key = Arc::new(KeyData::new(KeyType::P256Private, key_bytes.to_vec()));
        // Deriving a public JWK also validates the P-256 private scalar.
        let public_key = atproto_oauth::jwk::generate(&signing_key).context("invalid OAuth P-256 signing key")?;
        let client_id = format!("{origin}/oauth/client-metadata.json");
        let redirect_uri = format!("{origin}/oauth/callback");
        let client = login::Client::new(
            fetcher.clone(),
            resolver,
            client_id.clone(),
            redirect_uri.clone(),
            Arc::clone(&signing_key),
        );
        let store = SessionStore::from_file(pool.clone(), session_key_file).context("session sealing key")?;
        let pds = PdsClient::new(
            fetcher,
            store.clone(),
            OAuthClient {
                redirect_uri,
                client_id,
                private_signing_key_data: Arc::unwrap_or_clone(signing_key),
            },
        );
        Ok(Arc::new(Self {
            origin,
            default_pds,
            client,
            pool,
            store,
            pds,
            jwks: json!({"keys": [public_key]}),
            private_consent: None,
            member_scene_continuation: false,
            players: players::Directory::default(),
            mail: None,
        }))
    }

    /// DPoP-authenticated PDS operations for AppView write procedures.
    #[must_use]
    pub fn pds(&self) -> &PdsClient {
        &self.pds
    }

    /// Combines cookie sessions with the existing service authenticator.
    /// Present but invalid or ambiguous credentials never become anonymous.
    #[must_use]
    pub fn authenticate(&self, service_auth: Authenticate) -> Authenticate {
        let store = self.store.clone();
        let origin: Arc<str> = Arc::from(self.origin.as_str());
        Arc::new(move |context| {
            let store = store.clone();
            let service_auth = Arc::clone(&service_auth);
            let origin = Arc::clone(&origin);
            Box::pin(async move {
                if context.headers.contains_key(header::COOKIE) && context.headers.contains_key(header::AUTHORIZATION) {
                    return Err(XrpcError::InvalidRequest(
                        "requests must not combine Cookie and Authorization credentials".into(),
                    ));
                }
                let read = read_wire::is_method(context.nsid);
                let continuation = continuation_wire::is_method(context.nsid);
                let post = members_post::is_method(context.nsid);
                let members_play = read || continuation || post;
                let cookie = unique_cookie(context.headers, SESSION_COOKIE).map_err(|()| XrpcError::AuthRequired)?;
                let Some(cookie) = cookie else {
                    if members_play || context.headers.contains_key(accounts::ACCOUNT) {
                        return Err(XrpcError::AuthRequired);
                    }
                    return service_auth(context).await;
                };
                if *context.method != axum::http::Method::GET && !trusted_origin(context.headers, &origin) {
                    return Err(XrpcError::AuthRequired);
                }
                let creation_observation = matches!(
                    context.nsid,
                    motet_lexicons::at_motet_pilot_getmembersworldcreationcapability::NSID
                        | motet_lexicons::at_motet_pilot_getmembersworldattempt::NSID
                        | motet_lexicons::at_motet_pilot_resumememberroster::NSID
                );
                // Status and intent checks must not recover an interrupted refresh.
                let session = accounts::authenticate(&store, cookie, creation_observation || members_play)
                    .await
                    .map_err(|_| {
                        if read {
                            read_wire::unavailable()
                        } else if continuation {
                            continuation_wire::unavailable()
                        } else if post {
                            members_post::unavailable()
                        } else if entry::is_method(context.nsid) {
                            entry::unavailable()
                        } else {
                            XrpcError::Internal
                        }
                    })?
                    .ok_or(XrpcError::AuthRequired)?;
                let pin = *context.method != axum::http::Method::GET && cookie.contains('.');
                if !accounts::matches_account(context.headers, &session.grant.did, pin) {
                    return Err(XrpcError::AuthRequired);
                }
                Ok(Caller::AppviewSession {
                    did: session.grant.did,
                    handle: session.grant.handle,
                })
            })
        })
    }

    /// Resolves a verified handle for `did`, falling back to `handle.invalid`
    /// when no bi-directionally verified handle is available.
    pub async fn account_handle(&self, did: &str) -> Result<String, XrpcError> {
        if let Some((_, session)) = self
            .store
            .find_account_session::<Grant>(did, |grant| &grant.did)
            .await
            .map_err(|_| XrpcError::Internal)?
        {
            return Ok(session.grant.handle);
        }
        let has_accounts: (bool,) = sqlx::query_as("SELECT to_regclass('projection.accounts') IS NOT NULL")
            .fetch_one(&self.pool)
            .await
            .map_err(|_| XrpcError::Internal)?;
        if has_accounts.0 {
            let projected: Option<(Option<String>,)> =
                sqlx::query_as("SELECT handle FROM projection.accounts WHERE did = $1 AND active")
                    .bind(did)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|_| XrpcError::Internal)?;
            if let Some((Some(handle),)) = projected
                && matches!(parse_input(&handle), Ok(InputType::Handle(parsed)) if parsed.eq_ignore_ascii_case(&handle))
            {
                return Ok(handle);
            }
        }
        if let Some(handle) = self.client.verified_account_handle(did).await {
            return Ok(handle);
        }
        Ok("handle.invalid".to_owned())
    }

    /// Check before the owner fills out the form. There is no World DID yet,
    /// so only a permission covering any audience can be relied on here.
    pub(crate) async fn can_manage_worlds(&self, headers: &HeaderMap, did: &str) -> Result<bool, XrpcError> {
        let grant = self.current_grant(headers).await?;
        if grant.did != did {
            return Err(XrpcError::AuthRequired);
        }
        Ok(
            atproto_oauth::scopes::ScopesSet::from_scope_string_for(&grant.scope, did)
                .allows_rpc(motet_lexicons::at_motet_pilot_play_manageworld::NSID, "*"),
        )
    }

    /// Recheck the selected account and permission. The PDS can narrow
    /// the grant while refreshing its token.
    pub(crate) async fn check_browser_rpc(
        &self,
        headers: &HeaderMap,
        did: &str,
        audience: &str,
        method: &str,
    ) -> Result<(), XrpcError> {
        if !headers.contains_key(accounts::ACCOUNT) {
            return Err(XrpcError::AuthRequired);
        }
        self.check_legacy_browser_rpc(headers, did, audience, method).await
    }

    /// Only the original scene methods allow an unbound single-account
    /// cookie without the account header. A supplied header must still match.
    pub(crate) async fn check_legacy_browser_rpc(
        &self,
        headers: &HeaderMap,
        did: &str,
        audience: &str,
        method: &str,
    ) -> Result<(), XrpcError> {
        let cookie = accounts::browser_cookie(headers)
            .map_err(|_| XrpcError::AuthRequired)?
            .ok_or(XrpcError::AuthRequired)?;
        if !matches_account(headers, did, cookie.contains('.')) {
            return Err(XrpcError::AuthRequired);
        }
        let session = accounts::authenticate(&self.store, cookie, false)
            .await
            .map_err(|_| XrpcError::Internal)?
            .ok_or(XrpcError::AuthRequired)?;
        require_rpc(&session.grant, did, audience, method)
    }

    /// Only for a service caller already authorized by `delegated_session`.
    /// Never spend its token again or switch to a newer session for this DID.
    pub(crate) async fn check_delegated_rpc(
        &self,
        reference: &SessionRef,
        did: &str,
        audience: &str,
        method: &str,
    ) -> Result<(), XrpcError> {
        let session = self
            .store
            .get_session_by_ref::<Grant>(reference)
            .await
            .map_err(|_| XrpcError::Internal)?
            .ok_or_else(oauth_session_required)?;
        require_rpc(&session.grant, did, audience, method)
    }

    /// Authorizes an AppView PDS or tenor delegation for either a browser
    /// session cookie or a single-use `Caller::Service` token backed by an
    /// active unrevoked AppView OAuth grant.
    pub async fn delegated_session(
        &self,
        caller: &Caller,
        headers: &HeaderMap,
    ) -> Result<(String, SessionRef), XrpcError> {
        match caller {
            Caller::AppviewSession { did, .. } => {
                // Renewal keeps the session's id. Recheck the whole cookie so
                // a request it overtook cannot borrow the new grant.
                let cookie = unique_cookie(headers, SESSION_COOKIE)
                    .map_err(|()| XrpcError::AuthRequired)?
                    .ok_or(XrpcError::AuthRequired)?;
                accounts::authenticate(&self.store, cookie, false)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                    .filter(|session| session.grant.did == *did)
                    .ok_or(XrpcError::AuthRequired)?;
                let reference = SessionRef::from_cookie(accounts::active(cookie)).ok_or(XrpcError::AuthRequired)?;
                Ok((did.clone(), reference))
            }
            Caller::Service {
                did, jti, expires_at, ..
            } => {
                let did = bare_account_did(did)?;
                let jti = jti
                    .as_deref()
                    .filter(|id| (1..=256).contains(&id.len()))
                    .ok_or(XrpcError::AuthRequired)?;
                let expires_at = i64::try_from(*expires_at)
                    .ok()
                    .and_then(|secs| DateTime::<Utc>::from_timestamp(secs, 0))
                    .ok_or(XrpcError::AuthRequired)?;
                let fresh = self
                    .store
                    .consume_service_jti(did, jti, expires_at)
                    .await
                    .map_err(|_| XrpcError::Internal)?;
                if !fresh {
                    return Err(XrpcError::AuthRequired);
                }
                let Some((reference, _)) = self
                    .store
                    .find_account_session::<Grant>(did, |grant| &grant.did)
                    .await
                    .map_err(|_| XrpcError::Internal)?
                else {
                    return Err(oauth_session_required());
                };
                Ok((did.to_owned(), reference))
            }
            Caller::Anonymous | Caller::Account { .. } | Caller::SpaceCredential { .. } => Err(XrpcError::AuthRequired),
        }
    }

    /// Browser endpoints and public OAuth client documents.
    pub fn router(self: &Arc<Self>) -> axum::Router {
        self.router_with_scene_posting(scene_continuation::Posting::Unavailable)
    }

    pub(crate) fn router_with_scene_posting(self: &Arc<Self>, posting: scene_continuation::Posting) -> axum::Router {
        let router = axum::Router::new()
            .route("/oauth/client-metadata.json", get(metadata))
            .route("/oauth/jwks.json", get(jwks))
            .route("/oauth/sign-in", post(sign_in))
            .route("/oauth/sign-in-hints", post(players::sign_in_hints))
            .route("/oauth/sign-up", post(sign_up))
            .route("/oauth/callback", get(callback))
            .route("/oauth/players", post(players::search))
            .route("/oauth/inbox-email", post(inbox_email::handle))
            .route("/oauth/accounts", get(accounts::list))
            .route("/oauth/switch", post(accounts::switch))
            .route("/oauth/sign-out", post(accounts::sign_out))
            .route("/oauth/sign-out-all", post(accounts::sign_out_all))
            .route("/oauth/sign-out-everywhere", post(accounts::sign_out_everywhere));
        let router = if self.private_consent_enabled() {
            router.route(private_consent::CALLBACK, get(private_consent::callback))
        } else {
            router
        };
        let router = if self.member_scene_continuation_enabled() {
            router.route(
                scene_continuation::CALLBACK,
                get(scene_continuation::callback).layer(axum::Extension(posting)),
            )
        } else {
            router
        };
        router
            .layer(axum::middleware::map_response(browser_response))
            .with_state(Arc::clone(self))
    }
}

fn read_key(path: &Path) -> anyhow::Result<[u8; 32]> {
    let contents = std::fs::read(path)?;
    if let Ok(bytes) = <[u8; 32]>::try_from(contents.as_slice()) {
        return Ok(bytes);
    }
    let text = std::str::from_utf8(&contents)?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(text.trim())?;
    <[u8; 32]>::try_from(decoded.as_slice()).map_err(|_| anyhow::anyhow!("key must be 32 bytes"))
}

#[derive(Debug)]
enum Error {
    Invalid,
    Forbidden,
    Changed,
    Limit,
    Duplicate,
    Replace,
    Resume,
    Internal,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Invalid => (StatusCode::BAD_REQUEST, "The login request is invalid or expired."),
            Self::Forbidden => (StatusCode::FORBIDDEN, "The request origin is not permitted."),
            Self::Changed => return account_conflict("changed", "Check your signed-in accounts and try again."),
            Self::Limit => return account_conflict("limit", "Five accounts are already signed in."),
            Self::Duplicate => return account_conflict("duplicate", "This account is already signed in."),
            Self::Replace => return account_conflict("replace", "Signing in will sign out the saved accounts."),
            Self::Resume => {
                return account_conflict("resume", "Sign back in with the same account to keep saved accounts.");
            }
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "The sign-in service is unavailable."),
        };
        no_store((status, Json(json!({"error": message}))).into_response())
    }
}

fn account_conflict(reason: &str, message: &str) -> Response {
    no_store((StatusCode::CONFLICT, Json(json!({"error": message, "reason": reason}))).into_response())
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

async fn browser_response(response: Response) -> Response {
    no_store(response)
}

async fn metadata(State(server): State<Arc<Server>>) -> Json<Value> {
    let mut redirect_uris = vec![format!("{}/oauth/callback", server.origin)];
    let scope = server.private_consent.as_ref().map(|config| {
        redirect_uris.push(format!("{}{}", server.origin, private_consent::CALLBACK));
        config.metadata_scope()
    });
    if server.member_scene_continuation_enabled() {
        redirect_uris.push(format!("{}{}", server.origin, scene_continuation::CALLBACK));
    }
    Json(json!({
        "client_id": format!("{}/oauth/client-metadata.json", server.origin),
        "client_name": "Motet",
        "client_uri": server.origin,
        "application_type": "web",
        "redirect_uris": redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "scope": scope.as_deref().unwrap_or(login::SCOPE),
        "token_endpoint_auth_method": "private_key_jwt",
        "token_endpoint_auth_signing_alg": "ES256",
        "dpop_bound_access_tokens": true,
        "jwks_uri": format!("{}/oauth/jwks.json", server.origin)
    }))
}

async fn jwks(State(server): State<Arc<Server>>) -> Json<Value> {
    Json(server.jwks.clone())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The browser sends separate flags; start rejects combinations."
)]
struct StartForm {
    identifier: Option<String>,
    return_to: Option<String>,
    #[serde(default)]
    add: bool,
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    renew: bool,
    #[serde(default)]
    resume: bool,
}

#[derive(Serialize, Deserialize)]
struct PendingLogin {
    pending: login::Pending,
    browser: accounts::Login,
    return_to: String,
}

async fn sign_in(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Form(query): Form<StartForm>,
) -> Result<Response, Error> {
    if !trusted_origin(&headers, &server.origin) {
        return Err(Error::Forbidden);
    }
    let identifier = query
        .identifier
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or(Error::Invalid)?;
    let target = if query.renew {
        login::Start::Renew(identifier)
    } else {
        login::Start::SignIn(identifier)
    };
    start(&server, &headers, target, &query).await
}

async fn sign_up(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Form(query): Form<StartForm>,
) -> Result<Response, Error> {
    if !trusted_origin(&headers, &server.origin) {
        return Err(Error::Forbidden);
    }
    if query.identifier.is_some() || query.renew || query.resume {
        return Err(Error::Invalid);
    }
    start(&server, &headers, login::Start::SignUp(&server.default_pds), &query).await
}

async fn start(
    server: &Server,
    headers: &HeaderMap,
    target: login::Start<'_>,
    form: &StartForm,
) -> Result<Response, Error> {
    let return_to = safe_return_path(&server.origin, form.return_to.as_deref().unwrap_or("/"))?;
    let mode = match (form.add, form.replace, form.renew, form.resume) {
        (true, false, false, false) => accounts::Mode::Add,
        (false, true, false, false) => accounts::Mode::ReplaceExpired,
        (false, false, false, true) => accounts::Mode::Resume,
        (false, false, true, false) if !return_to.contains(['?', '#']) => {
            accounts::Mode::Renew(form.identifier.as_deref().ok_or(Error::Invalid)?)
        }
        (false, false, false, false) => accounts::Mode::SignIn,
        _ => return Err(Error::Invalid),
    };
    let (browser, slot) = accounts::Login::start(server, headers, mode).await?;
    let started = server.client.start(target).await.map_err(|_| Error::Invalid)?;
    let pending = PendingLogin {
        pending: started.pending,
        browser,
        return_to,
    };
    if !slot
        .activate(&server.store, &started.state, &pending)
        .await
        .map_err(|_| Error::Internal)?
    {
        return Err(Error::Changed);
    }
    login_response(&started.location, LOGIN_COOKIE, &slot.binding)
}

async fn stage_login<T: Serialize + Sync>(
    server: &Server,
    started: login::Started,
    envelope: impl FnOnce(login::Pending) -> T,
) -> Result<Response, Error> {
    let name = login_cookie_name(&started.state)?;
    let binding = generate_state();
    let expires_at = Utc::now() + Duration::seconds(LOGIN_SECONDS);
    let pending = envelope(started.pending);
    server
        .store
        .store_private_pending(&started.state, &binding, &pending, expires_at)
        .await
        .map_err(|_| Error::Internal)?;
    login_response(&started.location, &name, &binding)
}

fn login_response(location: &str, name: &str, binding: &str) -> Result<Response, Error> {
    let mut response = Json(json!({"authorizeUrl": location})).into_response();
    set_cookie(&mut response, name, binding, LOGIN_SECONDS)?;
    Ok(no_store(response))
}

#[derive(Deserialize)]
struct CallbackQuery {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: String,
}

async fn callback(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Result<Response, Error> {
    if !valid_state(&query.state)
        || query.state.starts_with(private_consent::STATE_PREFIX)
        || query.state.starts_with(scene_continuation::PREFIX)
    {
        return Err(Error::Invalid);
    }
    let binding = unique_cookie(&headers, LOGIN_COOKIE)
        .map_err(|()| Error::Invalid)?
        .ok_or(Error::Invalid)?;
    let pending: PendingLogin = server
        .store
        .consume_pending(&query.state, binding)
        .await
        .map_err(|_| Error::Internal)?
        .ok_or(Error::Invalid)?;
    if !pending.pending.matches_callback(&query.state, &query.iss) {
        return Err(Error::Invalid);
    }
    if !pending.browser.matches_cookie(&headers)? {
        return Ok(pending.browser.recover(&pending.return_to, "changed"));
    }
    let code = match (query.code.as_deref(), query.error.as_deref()) {
        (Some(code), None) => code,
        (None, Some("access_denied")) => return Ok(pending.browser.recover(&pending.return_to, "cancelled")),
        (None, Some(_)) => return Ok(pending.browser.recover(&pending.return_to, "failed")),
        _ => return Err(Error::Invalid),
    };
    let Ok(grant) = server
        .client
        .finish(pending.pending, code, &query.state, &query.iss)
        .await
    else {
        return Ok(pending.browser.recover(&pending.return_to, "failed"));
    };
    let cookie = match pending.browser.finish(&server, &headers, &grant, &query.state).await {
        Err(Error::Changed) => return Ok(pending.browser.recover(&pending.return_to, "changed")),
        Err(Error::Duplicate) => return Ok(pending.browser.recover(&pending.return_to, "duplicate")),
        result => result?,
    };
    let mut response = Redirect::to(&pending.return_to).into_response();
    set_cookie(&mut response, SESSION_COOKIE, &cookie, SESSION_DAYS * 86_400)?;
    // Let the short-lived binding expire. Clearing it could interrupt a
    // later attempt if the browser receives these replies out of order.
    Ok(no_store(response))
}

fn trusted_origin(headers: &HeaderMap, origin: &str) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    origins.next().and_then(|value| value.to_str().ok()) == Some(origin) && origins.next().is_none()
}

fn valid_state(state: &str) -> bool {
    (16..=128).contains(&state.len())
        && state
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn login_cookie_name(state: &str) -> Result<String, Error> {
    if !valid_state(state) {
        return Err(Error::Invalid);
    }
    Ok(format!("__Host-motet_login_{state}"))
}

fn set_cookie(response: &mut Response, name: &str, value: &str, max_age: i64) -> Result<(), Error> {
    let value = HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}"
    ))
    .map_err(|_| Error::Internal)?;
    response.headers_mut().append(header::SET_COOKIE, value);
    Ok(())
}

/// Extracts the authenticated bare account DID from a browser session or
/// verified service-auth caller. Service-fragment issuers are rejected.
pub fn account_did(caller: &Caller) -> Result<&str, XrpcError> {
    match caller {
        Caller::AppviewSession { did, .. } => Ok(did.as_str()),
        Caller::Service { did, .. } => bare_account_did(did),
        Caller::Anonymous | Caller::Account { .. } | Caller::SpaceCredential { .. } => Err(XrpcError::AuthRequired),
    }
}

fn bare_account_did(did: &str) -> Result<&str, XrpcError> {
    match parse_input(did) {
        Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == did => Ok(did),
        _ => Err(XrpcError::AuthRequired),
    }
}

fn require_rpc(grant: &Grant, did: &str, audience: &str, method: &str) -> Result<(), XrpcError> {
    if grant.did != did {
        return Err(XrpcError::AuthRequired);
    }
    if grant.expires_at <= Utc::now().timestamp()
        || !atproto_oauth::scopes::ScopesSet::from_scope_string_for(&grant.scope, did).allows_rpc(method, audience)
    {
        return Err(oauth_session_required());
    }
    Ok(())
}

fn oauth_session_required() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::FORBIDDEN,
        name: "OAuthSessionRequired",
        message: "AppView PDS and tenor delegation requires an active AppView OAuth session; sign in to the AppView or call the tenor directly".into(),
    }
}

/// Extracts the opaque session credential from an XRPC handler's headers.
///
/// Only call this after the registry authorizes [`motet_xrpc::Access::AppviewSession`].
/// Extraction alone does not authenticate the request or check its origin. Pass
/// the result to [`PdsClient::service_token`] or [`PdsClient::create_record`].
pub fn session_cookie(headers: &HeaderMap) -> Result<&str, XrpcError> {
    unique_cookie(headers, SESSION_COOKIE)
        .map_err(|()| XrpcError::AuthRequired)?
        .map(accounts::active)
        .ok_or(XrpcError::AuthRequired)
}

fn unique_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ()> {
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        let value = header.to_str().map_err(|_| ())?;
        for item in value.split(';') {
            let Some((key, value)) = item.trim().split_once('=') else {
                continue;
            };
            if key == name && (found.replace(value).is_some() || value.is_empty() || value.len() > 256) {
                return Err(());
            }
        }
    }
    Ok(found)
}

fn safe_return_path(origin: &str, path: &str) -> Result<String, Error> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.bytes().any(|byte| byte.is_ascii_control() || byte == b'\\')
    {
        return Err(Error::Invalid);
    }
    // Encoded separators and controls can be reinterpreted by intermediaries.
    // Read through repeated encoding: `%252F` becomes a slash if decoded twice.
    for encoded in path.as_bytes().split(|byte| *byte == b'%').skip(1) {
        let mut encoded = encoded;
        while let Some(rest) = encoded.strip_prefix(b"25") {
            encoded = rest;
        }
        let [first, second, ..] = encoded else { continue };
        let hex = |byte: u8| char::from(byte).to_digit(16);
        let (Some(high), Some(low)) = (hex(*first), hex(*second)) else {
            continue;
        };
        // URL encoders leave letters and digits alone. Encoding one can hide
        // another escape, as in `%25%32%46`.
        if char::from_u32(high * 16 + low)
            .is_some_and(|c| c.is_ascii_control() || c.is_ascii_alphanumeric() || matches!(c, '/' | '\\'))
        {
            return Err(Error::Invalid);
        }
    }
    let base = Url::parse(origin).map_err(|_| Error::Internal)?;
    let target = base.join(path).map_err(|_| Error::Invalid)?;
    // Dot segments can leave a path that reads as an authority on its own.
    if target.origin() != base.origin() || target.path().starts_with("//") {
        return Err(Error::Invalid);
    }
    Ok(path.to_owned())
}
