//! Outbound tenor calls and verified identity discovery for AppView writes.

use std::fmt;
use std::sync::Arc;

use atproto_identity::errors::ResolveError;
use atproto_identity::resolve::{HickoryDnsResolver, InputType, parse_input, resolve_handle};
use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_lexicon::validation::{ValidateFlags, validate_record};
use motet_lexicons::{
    Record as _, at_motet_pilot_play_memberoverview as overview, at_motet_pilot_play_memberturn as turn,
    at_motet_pilot_worldconfig::WorldConfig,
};
use motet_net::Fetcher;
use reqwest::StatusCode;
use serde_json::Value;
use url::Url;

const TENOR_FRAGMENT: &str = "motet_tenor";
const SCENE_COLLECTION: &str = "at.motet.pilot.scene";
const MEMBERS_CREATION_RECEIPT: &str = "at.motet.pilot.tenor.getMembersWorldCreationReceipt";

/// A resolved destination and the service-auth audience it represents.
/// Only this module can construct one, after checking its endpoint.
#[derive(Debug)]
pub struct Target {
    endpoint: Url,
    audience: String,
}

impl Target {
    /// The exact audience to request from the member's PDS.
    #[must_use]
    pub fn audience(&self) -> &str {
        &self.audience
    }

    /// The validated endpoint of this tenor.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        self.endpoint.as_str()
    }
}

pub(super) enum Speaker {
    Player,
    NpcSubjectToCheck,
}

pub(super) enum PublicPosting {
    Open,
    Archived,
    SceneMissing,
    InvalidCharacter,
    InvalidMention,
}

/// Failures that affect whether a write may be retried.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the World or identity could not be resolved")]
    NotFound,
    #[error("the tenor forbids this operation")]
    Forbidden,
    #[error("{0}")]
    InvalidRequest(String),
    #[error("the World rejected a conflicting mutation")]
    Conflict,
    #[error("the scene changed since the supplied swapRecord")]
    InvalidSwap,
    #[error("the scene is already closed")]
    SceneClosed,
    #[error("the tenor rejected the service token")]
    Unauthorized,
    #[error("this World does not support a members-only table")]
    TableNotSupported,
    #[error("the identity or tenor service is unavailable")]
    Upstream,
}

/// Resolves World services and sends bounded XRPC requests without retaining tokens.
pub struct Client {
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
    dns: HickoryDnsResolver,
    default: Target,
    conversion: Option<reqwest::header::HeaderValue>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TenorClient")
            .field("default", &self.default)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Validate the configured creation service before accepting writes.
    pub fn new(
        fetcher: Fetcher,
        resolver: Arc<dyn IdentityResolver>,
        default_tenor_url: &str,
        default_tenor_did: &str,
    ) -> anyhow::Result<Self> {
        match parse_input(default_tenor_did) {
            Ok(InputType::Plc(did) | InputType::Web(did)) if did == default_tenor_did => {}
            _ => anyhow::bail!("the default tenor DID must be a supported bare DID"),
        }
        let endpoint = endpoint(&fetcher, default_tenor_url)
            .map_err(|()| anyhow::anyhow!("the default tenor URL is not permitted"))?;
        Ok(Self {
            fetcher,
            resolver,
            dns: HickoryDnsResolver::create_resolver(&[]),
            conversion: None,
            default: Target {
                endpoint,
                audience: default_tenor_did.to_owned(),
            },
        })
    }

    /// Bind the owner handoff to this AppView and its configured host only.
    pub fn with_conversion_key(mut self, key: [u8; 32]) -> anyhow::Result<Self> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let mut header = reqwest::header::HeaderValue::try_from(URL_SAFE_NO_PAD.encode(key))?;
        header.set_sensitive(true);
        self.conversion = Some(header);
        Ok(self)
    }

    pub(crate) const fn conversion_configured(&self) -> bool {
        self.conversion.is_some()
    }

    pub(super) async fn convert_world(&self, target: &Target, token: &str, body: &Value) -> Result<Value, ClientError> {
        let method = motet_lexicons::at_motet_pilot_play_convertworld::NSID;
        let credential = self.conversion.as_ref().ok_or(ClientError::NotFound)?;
        if target.endpoint != self.default.endpoint {
            return Err(ClientError::NotFound);
        }
        let response = self
            .post_request(target, token, method, body)?
            .header("x-motet-conversion", credential.clone())
            .send()
            .await
            .map_err(|_| ClientError::Upstream)?;
        self.response(method, response).await
    }

    /// The configured creation service, whose audience is the bare service DID.
    #[must_use]
    pub fn default_target(&self) -> &Target {
        &self.default
    }

    pub(crate) fn roster_client<'a>(
        &'a self,
        pds: &'a crate::auth::pds::PdsClient,
    ) -> Result<crate::private_spaces::credential::Client<'a>, crate::private_spaces::credential::Error> {
        crate::private_spaces::credential::Client::new(pds, self.resolver.as_ref(), self.default.endpoint.as_str())
    }

    /// Resolve a World's own tenor service, never a service named by a request.
    pub async fn world_target(&self, world: &str) -> Result<Target, ClientError> {
        match parse_input(world) {
            Ok(InputType::Plc(did) | InputType::Web(did)) if did == world => {}
            _ => return Err(ClientError::InvalidRequest("world must be a supported bare DID".into())),
        }
        let document = self
            .resolver
            .resolve(world)
            .await
            .map_err(|error| resolution_error(&error))?;
        if document.id != world {
            return Err(ClientError::NotFound);
        }
        let mut entries = document
            .service
            .iter()
            .filter(|service| service.id == "#motet_tenor" || service.id.strip_prefix(world) == Some("#motet_tenor"));
        let service = entries.next().ok_or(ClientError::NotFound)?;
        if entries.next().is_some() || service.r#type.as_str() != Some("MotetTenor") {
            return Err(ClientError::NotFound);
        }
        let address = service.service_endpoint.as_uri().ok_or(ClientError::NotFound)?;
        let endpoint = endpoint(&self.fetcher, address).map_err(|()| ClientError::Upstream)?;
        Ok(Target {
            endpoint,
            audience: format!("{world}#{TENOR_FRAGMENT}"),
        })
    }

    /// Confirm hosting at the already-verified tenor without fetching records or projections.
    pub(super) async fn require_hosted_world(&self, target: &Target, world: &str) -> Result<(), ClientError> {
        let mut url = method_url(target, "com.atproto.sync.getRepoStatus")?;
        url.query_pairs_mut().append_pair("did", world);
        let reply = self
            .fetcher
            .get(url.as_str())
            .await
            .map_err(|_| ClientError::Upstream)?;
        let value: Value = serde_json::from_slice(&reply.body).map_err(|_| ClientError::Upstream)?;
        if reply.status == StatusCode::NOT_FOUND && value.get("error").and_then(Value::as_str) == Some("RepoNotFound") {
            return Err(ClientError::NotFound);
        }
        if reply.status != StatusCode::OK
            || value.get("did").and_then(Value::as_str) != Some(world)
            || value.get("active").and_then(Value::as_bool) != Some(true)
        {
            return Err(ClientError::Upstream);
        }
        Ok(())
    }

    /// Public scenes stay readable during archive. Check the current World
    /// config on the same host, not a possibly older projection of its repo.
    pub(super) async fn public_posting(
        &self,
        world: &str,
        scene: &str,
        author: &str,
        post: &Value,
    ) -> Result<PublicPosting, ClientError> {
        let target = self.world_target(world).await?;
        self.public_posting_at(&target, world, scene, author, post, Speaker::Player)
            .await
    }

    pub(super) async fn public_posting_at(
        &self,
        target: &Target,
        world: &str,
        scene: &str,
        author: &str,
        post: &Value,
        speaker: Speaker,
    ) -> Result<PublicPosting, ClientError> {
        let Some(scene) = self.public_record(target, world, SCENE_COLLECTION, scene).await? else {
            return Ok(PublicPosting::SceneMissing);
        };
        let cast = scene
            .get("cast")
            .and_then(Value::as_array)
            .ok_or(ClientError::Upstream)?;
        if scene.get("state").and_then(Value::as_str) != Some("open")
            || !cast.iter().any(|did| did.as_str() == Some(author))
        {
            return Ok(PublicPosting::SceneMissing);
        }
        // An edit preserves its recipients even if a player has since left.
        if post.get("previousAdmission").is_none()
            && let Some(mentions) = post.get("mentions")
        {
            let players = mentions.as_array().ok_or(ClientError::Upstream)?;
            if players.iter().any(|did| did.as_str().is_none() || !cast.contains(did)) {
                return Ok(PublicPosting::InvalidMention);
            }
        }
        let roles = scene
            .get("characters")
            .map(motet_lexicons::character_choices)
            .transpose()
            .map_err(|_| ClientError::Upstream)?
            .flatten();
        let register = post
            .get("register")
            .and_then(Value::as_str)
            .ok_or(ClientError::Upstream)?;
        let valid = match speaker {
            Speaker::Player => {
                post.get("npc").is_none()
                    && motet_lexicons::valid_post_character(
                        author,
                        register,
                        post.get("character").and_then(Value::as_str),
                        roles.as_deref().unwrap_or_default(),
                    )
            }
            Speaker::NpcSubjectToCheck => crate::api::npc_grant(post, author, false).is_some(),
        };
        if !valid {
            return Ok(PublicPosting::InvalidCharacter);
        }
        if self.archived(target, world).await? {
            return Ok(PublicPosting::Archived);
        }
        Ok(PublicPosting::Open)
    }

    /// Check public metadata only. The player's identity and text stay local.
    pub(crate) async fn public_world_open(&self, world: &str) -> Result<bool, ClientError> {
        let target = self.world_target(world).await?;
        self.require_hosted_world(&target, world).await?;
        Ok(!self.archived(&target, world).await?)
    }

    async fn archived(&self, target: &Target, world: &str) -> Result<bool, ClientError> {
        let Some(value) = self.public_record(target, world, WorldConfig::NSID, "self").await? else {
            // Legacy Worlds have no settings record.
            return Ok(false);
        };
        let catalog = motet_lexicons::catalog().map_err(|_| ClientError::Upstream)?;
        validate_record(WorldConfig::NSID, &value, catalog, ValidateFlags::empty())
            .map_err(|_| ClientError::Upstream)?;
        // Serde treats an explicit null as omission. Only reopening clears the field.
        if value.pointer("/config/archived").is_some_and(Value::is_null) {
            return Err(ClientError::Upstream);
        }
        let record: WorldConfig = serde_json::from_value(value).map_err(|_| ClientError::Upstream)?;
        if record.extra.len() != 1 || !record.config.valid() {
            return Err(ClientError::Upstream);
        }
        match record.config.archived {
            None => Ok(false),
            Some(true) => Ok(true),
            Some(false) => Err(ClientError::Upstream),
        }
    }

    async fn public_record(
        &self,
        target: &Target,
        world: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<Option<Value>, ClientError> {
        let mut url = method_url(target, "com.atproto.repo.getRecord")?;
        url.query_pairs_mut()
            .append_pair("repo", world)
            .append_pair("collection", collection)
            .append_pair("rkey", rkey);
        self.fetcher
            .check_destination(&url)
            .map_err(|_| ClientError::Upstream)?;
        let response = self
            .fetcher
            .client()
            .get(url)
            .header(reqwest::header::CACHE_CONTROL, "no-cache, no-store")
            .send()
            .await
            .map_err(|_| ClientError::Upstream)?;
        let (status, record) = self.response_parts(response).await?;
        let Some(Value::Object(mut record)) = record else {
            return Err(ClientError::Upstream);
        };
        if matches!(status, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND)
            && record.get("error").and_then(Value::as_str) == Some("RecordNotFound")
            && record.keys().all(|key| matches!(key.as_str(), "error" | "message"))
            && record.get("message").is_none_or(Value::is_string)
        {
            return Ok(None);
        }
        let value = record.remove("value").ok_or(ClientError::Upstream)?;
        let uri = format!("at://{world}/{collection}/{rkey}");
        let cid = record.get("cid").and_then(Value::as_str).ok_or(ClientError::Upstream)?;
        if status != StatusCode::OK
            || record.contains_key("error")
            || record.get("uri").and_then(Value::as_str) != Some(uri.as_str())
            || value.get("$type").and_then(Value::as_str) != Some(collection)
            || atproto_dasl::compute_cid_from_json(&value)
                .map_err(|_| ClientError::Upstream)?
                .to_string()
                != cid
        {
            return Err(ClientError::Upstream);
        }
        Ok(Some(value))
    }

    /// Resolve an account identifier and require both halves of a handle binding.
    pub async fn member_did(&self, identifier: &str) -> Result<String, ClientError> {
        let parsed = parse_input(identifier)
            .map_err(|_| ClientError::InvalidRequest("cast contains an invalid account identifier".into()))?;
        let (did, handle) = match parsed {
            InputType::Plc(did) | InputType::Web(did) if did == identifier => (did, None),
            InputType::Handle(handle) if handle.eq_ignore_ascii_case(identifier) => {
                // The SDK also makes an HTTPS request to this untrusted handle.
                let handle_url = Url::parse(&format!("https://{handle}"))
                    .map_err(|_| ClientError::InvalidRequest("cast contains an invalid handle".into()))?;
                self.fetcher
                    .check_destination(&handle_url)
                    .map_err(|_| ClientError::NotFound)?;
                let did = resolve_handle(self.fetcher.client(), &self.dns, &handle)
                    .await
                    .map_err(|error| match error {
                        ResolveError::DNSResolverUnavailable { .. } => ClientError::Upstream,
                        _ => ClientError::NotFound,
                    })?;
                (did, Some(handle))
            }
            _ => {
                return Err(ClientError::InvalidRequest(
                    "cast contains an invalid account identifier".into(),
                ));
            }
        };
        // The handle lookup can itself return an arbitrary DID.
        match parse_input(&did) {
            Ok(InputType::Plc(parsed) | InputType::Web(parsed)) if parsed == did => {}
            _ => return Err(ClientError::NotFound),
        }
        let document = self
            .resolver
            .resolve(&did)
            .await
            .map_err(|error| resolution_error(&error))?;
        if document.id != did
            || handle
                .as_deref()
                .is_some_and(|handle| !document.confirms_handle(handle))
        {
            return Err(ClientError::NotFound);
        }
        Ok(did)
    }

    /// Submit to a previously checked target. The token must name that target
    /// and the exact method; its issuer and permissions are checked by the tenor.
    pub async fn post(&self, target: &Target, bearer: &str, method: &str, body: &Value) -> Result<Value, ClientError> {
        let response = self.send_post(target, bearer, method, body).await?;
        self.response(method, response).await
    }

    /// Look up the exact reserved intent at the configured creation authority.
    /// A proxy's 404 or a disabled method is not a verified receipt miss.
    pub(super) async fn members_creation_receipt(
        &self,
        bearer: &str,
        body: &Value,
    ) -> Result<Option<Value>, ClientError> {
        let response = self
            .send_post(&self.default, bearer, MEMBERS_CREATION_RECEIPT, body)
            .await?;
        let (status, value) = self.response_parts(response).await?;
        if status == StatusCode::NOT_FOUND
            && value
                .as_ref()
                .and_then(|value| value.get("error"))
                .and_then(Value::as_str)
                == Some("NotFound")
        {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(ClientError::Upstream);
        }
        value.map(Some).ok_or(ClientError::Upstream)
    }

    async fn send_post(
        &self,
        target: &Target,
        bearer: &str,
        method: &str,
        body: &Value,
    ) -> Result<reqwest::Response, ClientError> {
        self.post_request(target, bearer, method, body)?
            .send()
            .await
            .map_err(|_| ClientError::Upstream)
    }

    fn post_request(
        &self,
        target: &Target,
        bearer: &str,
        method: &str,
        body: &Value,
    ) -> Result<reqwest::RequestBuilder, ClientError> {
        let url = method_url(target, method)?;
        self.fetcher
            .check_destination(&url)
            .map_err(|_| ClientError::Upstream)?;
        Ok(self.fetcher.client().post(url).bearer_auth(bearer).json(body))
    }

    /// Query a checked tenor target with method-bound member service auth.
    pub async fn query(
        &self,
        target: &Target,
        bearer: &str,
        method: &str,
        params: &[(&str, &str)],
    ) -> Result<Value, ClientError> {
        let mut url = method_url(target, method)?;
        url.query_pairs_mut().extend_pairs(params.iter().copied());
        self.fetcher
            .check_destination(&url)
            .map_err(|_| ClientError::Upstream)?;
        let response = self
            .fetcher
            .client()
            .get(url)
            .bearer_auth(bearer)
            .send()
            .await
            .map_err(|_| ClientError::Upstream)?;
        self.response(method, response).await
    }

    async fn response(&self, method: &str, response: reqwest::Response) -> Result<Value, ClientError> {
        let (status, value) = self.response_parts(response).await?;
        if !status.is_success() {
            return Err(response_error(method, status, value.as_ref()));
        }
        value.ok_or(ClientError::Upstream)
    }

    async fn response_parts(
        &self,
        mut response: reqwest::Response,
    ) -> Result<(StatusCode, Option<Value>), ClientError> {
        let status = response.status();
        let limit = self.fetcher.max_response_bytes();
        if response.content_length().is_some_and(|length| length > limit) {
            return Err(ClientError::Upstream);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ClientError::Upstream)? {
            if u64::try_from(bytes.len())
                .map_err(|_| ClientError::Upstream)?
                .saturating_add(u64::try_from(chunk.len()).map_err(|_| ClientError::Upstream)?)
                > limit
            {
                return Err(ClientError::Upstream);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, serde_json::from_slice(&bytes).ok()))
    }
}

fn method_url(target: &Target, method: &str) -> Result<Url, ClientError> {
    if !atproto_record::nsid::is_valid_nsid(method) {
        return Err(ClientError::InvalidRequest("invalid tenor method".into()));
    }
    Url::parse(&format!(
        "{}/xrpc/{method}",
        target.endpoint.as_str().trim_end_matches('/')
    ))
    .map_err(|_| ClientError::Upstream)
}

// An unavailable directory is retryable; an absent DID is not.
fn resolution_error(error: &anyhow::Error) -> ClientError {
    match error.downcast_ref::<motet_net::FetchError>() {
        Some(motet_net::FetchError::Status(StatusCode::NOT_FOUND | StatusCode::GONE)) => ClientError::NotFound,
        _ => ClientError::Upstream,
    }
}

fn endpoint(fetcher: &Fetcher, address: &str) -> Result<Url, ()> {
    let url = Url::parse(address).map_err(|_| ())?;
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.scheme(), "http" | "https")
    {
        return Err(());
    }
    if !fetcher.allows_private_network() {
        validate_service_endpoint(address).map_err(|_| ())?;
    }
    fetcher.check_destination(&url).map_err(|_| ())?;
    Ok(url)
}

fn response_error(method: &str, status: StatusCode, body: Option<&Value>) -> ClientError {
    let code = body.and_then(|value| value.get("error")).and_then(Value::as_str);
    match status {
        StatusCode::UNAUTHORIZED => ClientError::Unauthorized,
        StatusCode::FORBIDDEN => ClientError::Forbidden,
        StatusCode::NOT_FOUND => ClientError::NotFound,
        StatusCode::CONFLICT if code == Some("Conflict") => ClientError::Conflict,
        // A proxy failure or a missing method says nothing about the World’s policy.
        StatusCode::NOT_IMPLEMENTED
            if matches!(method, overview::NSID | turn::NSID) && code == Some("NotSupported") =>
        {
            ClientError::TableNotSupported
        }
        StatusCode::BAD_REQUEST => match code {
            Some("Forbidden") => ClientError::Forbidden,
            Some("NotFound") => ClientError::NotFound,
            Some("InvalidSwap") => ClientError::InvalidSwap,
            Some("SceneClosed") => ClientError::SceneClosed,
            _ => {
                let message = body
                    .and_then(|value| value.get("message"))
                    .and_then(Value::as_str)
                    .map_or_else(
                        || "the tenor rejected the request".into(),
                        |message| message.chars().take(512).collect(),
                    );
                ClientError::InvalidRequest(message)
            }
        },
        _ => ClientError::Upstream,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use axum::extract::State;
    use axum::response::{IntoResponse as _, Response};
    use motet_net::Policy;
    use motet_net::identity::DidResolver;
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    use super::*;

    /// A legacy World can have readable scenes without table controls. A
    /// member refusal must still withdraw the scene, even with a stale error body.
    #[test]
    fn only_a_table_policy_response_can_disable_controls_without_refusing_access() {
        let reply = serde_json::json!({"error":"NotSupported"});
        let classify = |method, status| response_error(method, status, Some(&reply));
        for method in [overview::NSID, turn::NSID] {
            assert!(matches!(
                classify(method, StatusCode::NOT_IMPLEMENTED),
                ClientError::TableNotSupported
            ));
            assert!(matches!(
                classify(method, StatusCode::FORBIDDEN),
                ClientError::Forbidden
            ));
            assert!(matches!(
                response_error(method, StatusCode::NOT_IMPLEMENTED, None),
                ClientError::Upstream
            ));
        }
        assert!(matches!(
            classify(MEMBERS_CREATION_RECEIPT, StatusCode::NOT_IMPLEMENTED),
            ClientError::Upstream
        ));
    }

    #[tokio::test]
    async fn only_an_explicit_authority_miss_is_classified_as_absent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind fixture authority");
        let endpoint = format!("http://{}", listener.local_addr().expect("fixture authority address"));
        let replies = VecDeque::from([
            StatusCode::NOT_FOUND.into_response(),
            (
                StatusCode::NOT_IMPLEMENTED,
                axum::Json(serde_json::json!({"error":"MethodNotImplemented"})),
            )
                .into_response(),
            (StatusCode::OK, "not an XRPC response").into_response(),
            (
                StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({"error":"NotFound"})),
            )
                .into_response(),
        ]);
        let router = axum::Router::new()
            .route(
                &format!("/xrpc/{MEMBERS_CREATION_RECEIPT}"),
                axum::routing::post(next_reply),
            )
            .with_state(Arc::new(Mutex::new(replies)));
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve fixture authority");
        });
        let fetcher = Fetcher::new(Policy::default().allow_private()).expect("loopback fixture policy");
        let resolver = Arc::new(DidResolver::new(fetcher.clone(), &endpoint));
        let client = Client::new(fetcher, resolver, &endpoint, "did:web:tenor.example").expect("fixture authority");
        let body = serde_json::json!({"reservation":"fixture"});
        for _ in 0..3 {
            assert!(matches!(
                client.members_creation_receipt("fixture-token", &body).await,
                Err(ClientError::Upstream)
            ));
        }
        assert!(
            client
                .members_creation_receipt("fixture-token", &body)
                .await
                .expect("typed miss")
                .is_none()
        );
        server.abort();
    }

    async fn next_reply(State(replies): State<Arc<Mutex<VecDeque<Response>>>>) -> Response {
        replies
            .lock()
            .await
            .pop_front()
            .expect("one fixture response per request")
    }
}
