//! An invited player must both point at the configured PDS and have an active
//! account there. Anyone can put the operator's endpoint in their own DID.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use atproto_identity::model::Document;
use atproto_identity::validation::is_valid_did_method_plc;
use axum::http::{Extensions, StatusCode};
use motet_net::Fetcher;
use motet_xrpc::server::{Authenticate, Revalidate};
use motet_xrpc::{Caller, IdentityResolver, XrpcError, service_auth};
use serde::Deserialize;
use url::Url;

use crate::api;
use crate::authorization::Actor;
use crate::identity::receipt;
use crate::spaces::notify;
use crate::store::{Reader, keys};

/// Only a directory request authenticated against the active hosted account
/// may include private relationships in invited mode.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ActivePlayer;

pub(crate) struct Players {
    provider: Url,
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
}

#[derive(Deserialize)]
struct RepoStatus {
    did: String,
    active: bool,
    status: Option<String>,
}

impl Players {
    pub(crate) fn new(provider: Url, fetcher: Fetcher, resolver: Arc<dyn IdentityResolver>) -> Self {
        Self {
            provider,
            fetcher,
            resolver,
        }
    }

    pub(crate) fn matches(&self, document: &Document) -> bool {
        crate::pds::unique_endpoint(document).is_some_and(|endpoint| {
            endpoint == self.provider.as_str() || endpoint == self.provider.as_str().trim_end_matches('/')
        })
    }

    /// Check delegation holders and new invitation targets outside the shard writer.
    pub(crate) async fn check(&self, did: &str) -> Result<(), XrpcError> {
        if !is_valid_did_method_plc(did) {
            return Err(XrpcError::AuthRequired);
        }
        let document = self.resolver.resolve(did).await.map_err(|_| unavailable())?;
        if document.id != did || !self.matches(&document) {
            return Err(XrpcError::AuthRequired);
        }
        self.active(did).await
    }

    pub(crate) async fn active(&self, did: &str) -> Result<(), XrpcError> {
        if !is_valid_did_method_plc(did) {
            return Err(XrpcError::AuthRequired);
        }
        let mut url = self.provider.clone();
        url.set_path("/xrpc/com.atproto.sync.getRepoStatus");
        url.query_pairs_mut().append_pair("did", did);
        let result = tokio::time::timeout(Duration::from_secs(5), self.fetcher.get(url.as_str()))
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        if matches!(result.status, StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST) {
            return Err(XrpcError::AuthRequired);
        }
        if result.status != StatusCode::OK {
            return Err(unavailable());
        }
        let status: RepoStatus = serde_json::from_slice(&result.body).map_err(|_| unavailable())?;
        if status.did != did || !status.active || status.status.is_some() {
            return Err(XrpcError::AuthRequired);
        }
        Ok(())
    }

    pub(crate) fn authenticate(self: &Arc<Self>, reader: Reader, audience: String) -> Authenticate {
        let players = Arc::clone(self);
        let accepts: Arc<dyn Fn(&str) -> bool + Send + Sync> =
            Arc::new(move |aud| api::accepts_audience(aud, &audience));
        Arc::new(move |request| {
            let issuer = Arc::new(Issuer {
                players: Arc::clone(&players),
                hosted: OnceLock::new(),
            });
            let verify = service_auth::authenticate(Arc::<Issuer>::clone(&issuer), Arc::clone(&accepts));
            let reader = reader.clone();
            Box::pin(async move {
                let caller = verify(request).await?;
                let Caller::Service {
                    did,
                    lxm,
                    audience,
                    expires_at,
                    ..
                } = &caller
                else {
                    return Ok(caller);
                };
                let directory = lxm == crate::member_worlds::METHOD.nsid;
                if directory || requires_invite(&reader, &caller, lxm, audience).await? {
                    match issuer.check_player(did).await {
                        Ok(()) => issuer.mark_active(did, *expires_at, request.auth)?,
                        // Foreign or inactive accounts still see their public
                        // Worlds. A host outage must not look like a full list.
                        Err(XrpcError::AuthRequired) if directory => (),
                        Err(error) => return Err(error),
                    }
                }
                Ok(caller)
            })
        })
    }
}

// Observe the exact document used to verify this token. A second resolution
// might return a different key or service after a PLC change.
struct Issuer {
    players: Arc<Players>,
    hosted: OnceLock<bool>,
}

impl Issuer {
    fn mark_active(&self, did: &str, expires_at: u64, auth: &OnceLock<Extensions>) -> Result<(), XrpcError> {
        let players = Arc::clone(&self.players);
        let did = Arc::<str>::from(did);
        let check: Revalidate = Arc::new(move || {
            let players = Arc::clone(&players);
            let did = Arc::clone(&did);
            Box::pin(async move {
                // The old PDS may still report active after a move.
                players.check(&did).await?;
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| XrpcError::Internal)?;
                if now.as_secs() >= expires_at {
                    return Err(XrpcError::AuthRequired);
                }
                Ok(())
            })
        });
        let mut facts = Extensions::new();
        facts.insert(ActivePlayer);
        facts.insert(check);
        auth.set(facts).map_err(|_| XrpcError::Internal)
    }

    async fn check_player(&self, did: &str) -> Result<(), XrpcError> {
        if self.hosted.get() != Some(&true) {
            return Err(XrpcError::AuthRequired);
        }
        self.players.active(did).await
    }
}

#[async_trait]
impl IdentityResolver for Issuer {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        let document = self.players.resolver.resolve(did).await?;
        self.hosted
            .set(self.players.matches(&document))
            .map_err(|_| anyhow::anyhow!("multiple token issuers"))?;
        Ok(document)
    }
}

// Private post read-back must not send a Space credential to a new host if
// the author's DID changes after the service token check.
#[async_trait]
impl IdentityResolver for Players {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        let document = self.resolver.resolve(did).await?;
        anyhow::ensure!(document.id == did && self.matches(&document), "player account moved");
        Ok(document)
    }
}

async fn requires_invite(reader: &Reader, caller: &Caller, method: &str, audience: &str) -> Result<bool, XrpcError> {
    if method == api::RESERVE_MEMBERS_WORLD.nsid
        || method == api::CREATE_MEMBERS_WORLD.nsid
        || method == receipt::METHOD.nsid
        || method == crate::conversion::METHOD.nsid
        || method == crate::roster_consent::METHOD.nsid
        || method == crate::member_activity::METHOD.nsid
        || method == crate::scenes::member_edit::METHOD.nsid
        || method == crate::scenes::OPEN_MEMBERS
    {
        return Ok(true);
    }
    // An owner may remove their World even after losing access to private play.
    if method == crate::deletion::METHOD.nsid {
        return Ok(false);
    }
    // Revocations are sent by the credential authority, not a player. Keep
    // processing them even after an account loses access.
    if method == api::RESERVE_WORLD.nsid
        || method == api::CREATE_WORLD.nsid
        || method == notify::NOTIFY_CREDENTIALS_REVOKED_NSID
        // Activity names the tenor, not a World, and lists only public Worlds.
        || method == crate::activity::METHOD.nsid
    {
        return Ok(false);
    }
    let world = if method == notify::NOTIFY_REPO_UPDATE_NSID {
        motet_rules::Did::new(audience.strip_suffix("#atproto_pds").unwrap_or(audience))
    } else {
        Actor::world(caller).map_err(|_| XrpcError::AuthRequired)?
    };
    // A missing scene policy means public only for a World that already
    // exists. Check identity first: a private birth commits both together.
    if reader
        .get(&keys::world_info(&world))
        .await
        .map_err(|_| XrpcError::Internal)?
        .is_none()
    {
        return Err(XrpcError::AuthRequired);
    }
    Ok(reader
        .get(&keys::members_only_scenes(&world))
        .await
        .map_err(|_| XrpcError::Internal)?
        .is_some())
}

fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "UpstreamFailure",
        message: "player account status unavailable".into(),
    }
}
