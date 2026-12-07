//! Public World metadata, read from the World's own meta Space.
//!
//! A public declaration only discovers a candidate. Anonymous Space credentials
//! stay cached until near expiry, and each signed read must still pass the
//! authority's access checks. We read only the current profile, not the Space's
//! operation history: an earlier profile may have been private even when the
//! Space is public now.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use atproto_client::client::{Auth, CallLimits, DpopBody, xrpc_call_with_limits};
use atproto_client::errors::XrpcError;
use atproto_identity::key::{KeyType, generate_key, identify_key, to_public};
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_record::tid::Tid;
use atproto_space::SpaceUri;
use atproto_space::credential::verify_space_credential;
use atproto_space_client::{ResolvedKemKeys, SpaceAccess, SpaceClientError, SpaceCredentialGrant};
use motet_net::Fetcher;
use reqwest::{Method, header::HeaderMap};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Mutex;
use url::Url;

use crate::event::{Action, Event, SpaceRecordEvent};
use crate::indexer::{IndexError, Indexer};

const BETA_ABOUT: &str = "org.atgrp.about";
const CREDENTIAL: &str = "com.atproto.space.authorizeSpaceSync";
const CREDENTIAL_REFRESH_MARGIN_SECS: u64 = 60;

// The SDK's resolver adapter is generic, while the application shares a
// trait object with its other outbound clients.
struct Resolver(Arc<dyn IdentityResolver>);

#[async_trait]
impl IdentityResolver for Resolver {
    async fn resolve(&self, subject: &str) -> anyhow::Result<Document> {
        self.0.resolve(subject).await
    }
}

#[derive(Clone)]
struct CachedCredential {
    endpoint: String,
    signing_key: String,
    grant: SpaceCredentialGrant,
}

enum ReadFailure {
    Space(SpaceClientError),
    Invalid(anyhow::Error),
}

impl From<SpaceClientError> for ReadFailure {
    fn from(error: SpaceClientError) -> Self {
        Self::Space(error)
    }
}

/// A public-only reader. It never carries a member delegation or OAuth grant.
pub struct Client {
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
    kem_keys: ResolvedKemKeys<Resolver>,
    credentials: StdMutex<BTreeMap<(String, String), CachedCredential>>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublicSpaceClient").finish_non_exhaustive()
    }
}

impl Client {
    #[must_use]
    pub fn new(fetcher: Fetcher, resolver: Arc<dyn IdentityResolver>) -> Self {
        Self {
            fetcher,
            kem_keys: ResolvedKemKeys::new(Resolver(Arc::clone(&resolver))),
            resolver,
            credentials: StdMutex::new(BTreeMap::new()),
        }
    }

    /// Read the World's current public profile when its Space revision moves past `projected_rev`.
    pub async fn snapshot(
        &self,
        did: &str,
        space_text: &str,
        projected_rev: Option<&str>,
    ) -> anyhow::Result<Option<Snapshot>> {
        let space: SpaceUri = space_text.parse()?;
        anyhow::ensure!(
            space.to_string() == space_text && space.space_did == did && space.space_key.as_str() == "self",
            "declaration does not name the World's canonical meta Space"
        );
        let profile = match space.space_type.as_str() {
            "org.atgrp.meta" => BETA_ABOUT,
            "group.opensocial.meta" => "group.opensocial.profile",
            _ => anyhow::bail!("not a group meta Space"),
        };
        let document = self.resolver.resolve(did).await?;
        anyhow::ensure!(document.id == did, "DID document names another account");
        let endpoint = pds_endpoint(&self.fetcher, &document)?;
        let signing_multibase = document
            .verification_method_multibase("atproto")
            .ok_or_else(|| anyhow::anyhow!("World has no atproto signing key"))?;
        let signing_key = identify_key(signing_multibase)?;

        if let Some(grant) = self.cached_grant(did, space_text, &endpoint, signing_multibase) {
            match self
                .read_profile(&endpoint, &space, profile, projected_rev, &grant)
                .await
            {
                Ok(snapshot) => return Ok(snapshot),
                Err(ReadFailure::Space(error)) if should_refresh_credential(&error) => {
                    self.evict_grant(did, space_text);
                }
                Err(ReadFailure::Space(error)) => {
                    if should_evict_space(&error) {
                        self.evict_grant(did, space_text);
                    }
                    return Err(error.into());
                }
                Err(ReadFailure::Invalid(error)) => return Err(error),
            }
        }

        let grant = self.credential(&endpoint, &space, &signing_key).await?;
        self.store_grant(did, space_text, &endpoint, signing_multibase, &grant);
        match self
            .read_profile(&endpoint, &space, profile, projected_rev, &grant)
            .await
        {
            Ok(snapshot) => Ok(snapshot),
            Err(ReadFailure::Space(error)) => {
                if should_refresh_credential(&error) || should_evict_space(&error) {
                    self.evict_grant(did, space_text);
                }
                Err(error.into())
            }
            Err(ReadFailure::Invalid(error)) => Err(error),
        }
    }

    fn cached_grant(&self, did: &str, space: &str, endpoint: &str, signing_key: &str) -> Option<SpaceCredentialGrant> {
        let now = now_secs();
        let mut cache = self
            .credentials
            .lock()
            .expect("credential cache lock is never poisoned");
        let key = (did.to_owned(), space.to_owned());
        if let Some(entry) = cache.get(&key)
            && entry.endpoint == endpoint
            && entry.signing_key == signing_key
            && grant_is_fresh(&entry.grant, now)
        {
            return Some(entry.grant.clone());
        }
        cache.remove(&key);
        None
    }

    fn store_grant(&self, did: &str, space: &str, endpoint: &str, signing_key: &str, grant: &SpaceCredentialGrant) {
        if !grant_is_fresh(grant, now_secs()) {
            return;
        }
        let mut cache = self
            .credentials
            .lock()
            .expect("credential cache lock is never poisoned");
        cache.insert(
            (did.to_owned(), space.to_owned()),
            CachedCredential {
                endpoint: endpoint.to_owned(),
                signing_key: signing_key.to_owned(),
                grant: grant.clone(),
            },
        );
    }

    fn evict_grant(&self, did: &str, space: &str) {
        self.credentials
            .lock()
            .expect("credential cache lock is never poisoned")
            .remove(&(did.to_owned(), space.to_owned()));
    }

    fn retain_worlds(&self, active: &BTreeSet<(&str, &str)>) {
        self.credentials
            .lock()
            .expect("credential cache lock is never poisoned")
            .retain(|(did, space), _| active.contains(&(did.as_str(), space.as_str())));
    }

    async fn read_profile(
        &self,
        endpoint: &str,
        space: &SpaceUri,
        profile: &'static str,
        projected_rev: Option<&str>,
        grant: &SpaceCredentialGrant,
    ) -> Result<Option<Snapshot>, ReadFailure> {
        let mut access = SpaceAccess::credential(self.fetcher.client(), endpoint, grant).with_kem_keys(&self.kem_keys);
        access.limits.timeout = Duration::from_secs(10);
        access.limits.max_response_bytes = self.fetcher.max_response_bytes();
        let did = &space.space_did;
        let before = atproto_space_client::get_latest_commit(access, space, did).await?;
        // A malformed revision must never win the projection's lexical ordering.
        Tid::decode(&before.rev).map_err(|error| ReadFailure::Invalid(error.into()))?;
        if projected_rev.is_some_and(|rev| before.rev.as_str() <= rev) {
            return Ok(None);
        }
        let record = public_profile(access, space, profile).await?;
        let after = atproto_space_client::get_latest_commit(access, space, did).await?;
        if before != after {
            return Err(ReadFailure::Invalid(anyhow::anyhow!(
                "Space changed during the profile read"
            )));
        }
        Ok(Some(Snapshot {
            collection: profile,
            rev: after.rev,
            record: record.map(|record| (record.cid, record.value)),
        }))
    }

    async fn credential(
        &self,
        endpoint: &str,
        space: &SpaceUri,
        authority_key: &atproto_identity::key::KeyData,
    ) -> anyhow::Result<SpaceCredentialGrant> {
        #[derive(Deserialize)]
        struct Minted {
            credential: String,
        }

        let key = generate_key(KeyType::P256Private)?;
        let credential_key = to_public(&key)?.to_string();
        let url = Url::parse(&format!("{endpoint}/xrpc/{CREDENTIAL}"))?;
        self.fetcher.check_destination(&url)?;
        let request = json!({"space": space.to_string(), "credentialKey": credential_key});
        let response = xrpc_call_with_limits(
            self.fetcher.client(),
            &Auth::None,
            Method::POST,
            url.as_str(),
            Some(DpopBody::Json(&request)),
            &HeaderMap::new(),
            CallLimits::new(Duration::from_secs(10), self.fetcher.max_response_bytes()),
        )
        .await?;
        anyhow::ensure!(response.status.is_success(), "public Space credential was refused");
        let minted: Minted =
            serde_json::from_value(response.body.ok_or_else(|| anyhow::anyhow!("missing credential"))?)?;
        verify_space_credential(&minted.credential, &space.space_did, space, authority_key)?;
        Ok(SpaceCredentialGrant::from_parts(minted.credential, key)?)
    }
}

async fn public_profile(
    access: SpaceAccess<'_>,
    space: &SpaceUri,
    profile: &str,
) -> Result<Option<atproto_space_client::SpaceRecord>, ReadFailure> {
    let did = &space.space_did;
    if profile == BETA_ABOUT {
        // A declaration can outlive public access. A cached credential
        // is not permission to publish a new, members-only profile.
        let policy = atproto_space_client::get_record(access, space, did, "com.atproto.space.policy", "self").await?;
        if policy.value.get("$type").and_then(Value::as_str) != Some("com.atproto.space.policy")
            || policy.value.pointer("/policy/$type").and_then(Value::as_str) != Some("org.atgrp.policy")
        {
            return Err(ReadFailure::Invalid(anyhow::anyhow!("unexpected group policy type")));
        }
        if policy.value.pointer("/policy/publicRead").and_then(Value::as_bool) != Some(true) {
            return Ok(None);
        }
    }
    match atproto_space_client::get_record(access, space, did, profile, "self").await {
        Ok(record) if record.value.get("$type").and_then(Value::as_str) == Some(profile) => Ok(Some(record)),
        Ok(_) => Err(ReadFailure::Invalid(anyhow::anyhow!("unexpected profile record type"))),
        Err(SpaceClientError::Refused {
            error:
                XrpcError::Lexicon {
                    status: 400 | 404,
                    code,
                    ..
                },
            ..
        }) if code == "RecordNotFound" => Ok(None),
        Err(error) => Err(ReadFailure::Space(error)),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn grant_is_fresh(grant: &SpaceCredentialGrant, now: u64) -> bool {
    let margin = (grant.claims.exp.saturating_sub(grant.claims.iat) / 2).min(CREDENTIAL_REFRESH_MARGIN_SECS);
    grant.claims.exp > now.saturating_add(margin)
}

fn should_refresh_credential(error: &SpaceClientError) -> bool {
    matches!(
        error,
        SpaceClientError::Refused {
            error: XrpcError::Unauthorized { .. },
            ..
        }
    ) || matches!(
        error,
        SpaceClientError::Refused {
            error: XrpcError::Lexicon { status, code, .. },
            ..
        } if *status == 401 || matches!(code.as_str(), "CredentialRevoked" | "InvalidToken" | "ExpiredToken")
    )
}

fn should_evict_space(error: &SpaceClientError) -> bool {
    matches!(
        error,
        SpaceClientError::Refused {
            error: XrpcError::Lexicon { code, .. },
            ..
        } if matches!(code.as_str(), "SpaceNotFound" | "SpaceDeleted")
    )
}

// Check the DID's actual PDS service, not another service of the same type.
// The SDK uses Fetcher's underlying client, so the literal-address check is
// needed here as well as its DNS filtering, timeout and no-redirect policy.
fn pds_endpoint(fetcher: &Fetcher, document: &Document) -> anyhow::Result<String> {
    let endpoint = document
        .service
        .iter()
        .find(|service| {
            service.id == "#atproto_pds" || service.id.strip_prefix(document.id.as_str()) == Some("#atproto_pds")
        })
        .filter(|service| service.r#type.as_str() == Some("AtprotoPersonalDataServer"))
        .and_then(|service| service.service_endpoint.as_uri())
        .ok_or_else(|| anyhow::anyhow!("World has no PDS service"))?;
    let url = Url::parse(endpoint)?;
    anyhow::ensure!(
        url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
            && matches!(url.scheme(), "http" | "https"),
        "invalid PDS endpoint"
    );
    if !fetcher.allows_private_network() {
        validate_service_endpoint(endpoint)?;
    }
    fetcher.check_destination(&url)?;
    Ok(endpoint.trim_end_matches('/').to_owned())
}

/// Consistent profile state read at one Space commit revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub collection: &'static str,
    pub rev: String,
    pub record: Option<(String, Value)>,
}

/// A local persistence failure. Remote World failures are isolated and logged.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Index(#[from] IndexError),
}

/// Poll public World declarations and archive changed current profile snapshots.
///
/// All inputs use the same indexer as Tap. It is locked only for the final
/// declaration/projection check and archive-first ingest, not during network IO.
/// A failed host cannot stop other Worlds from being read. Database and indexer
/// failures are fatal: the caller must stop all ingestion.
///
/// # Errors
///
/// Returns a database or archive/projection failure. No remote failure deletes
/// a projected profile; a verified private policy or `RecordNotFound` hides it.
pub async fn sync(indexer: &Arc<Mutex<Indexer>>, pool: &PgPool, client: &Client) -> Result<(), Error> {
    let worlds: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT m.did, m.space, r.rev \
         FROM projection.public_world_meta m \
         LEFT JOIN projection.space_records r \
           ON r.space = m.space AND r.did = m.did AND r.collection = m.profile AND r.rkey = 'self' \
         ORDER BY m.did",
    )
    .fetch_all(pool)
    .await?;
    let active: BTreeSet<(&str, &str)> = worlds
        .iter()
        .map(|(did, space, _)| (did.as_str(), space.as_str()))
        .collect();
    client.retain_worlds(&active);
    for (did, space, projected_rev) in worlds {
        let snapshot = match client.snapshot(&did, &space, projected_rev.as_deref()).await {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(world = %did, %error, "public Space profile could not be read");
                continue;
            }
        };
        let mut indexer = indexer.lock().await;
        let still_public: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projection.public_world_meta WHERE did = $1 AND space = $2)",
        )
        .bind(&did)
        .bind(&space)
        .fetch_one(pool)
        .await?;
        if !still_public {
            continue;
        }
        let previous: Option<(String, Option<String>, Option<Value>)> = sqlx::query_as(
            "SELECT rev, cid, record FROM projection.space_records \
             WHERE space = $1 AND did = $2 AND collection = $3 AND rkey = 'self'",
        )
        .bind(&space)
        .bind(&did)
        .bind(snapshot.collection)
        .fetch_optional(pool)
        .await?;
        if previous.as_ref().is_some_and(|(rev, _, _)| rev >= &snapshot.rev) {
            continue;
        }
        let unchanged = match (&snapshot.record, &previous) {
            (Some((cid, record)), Some((_, Some(old_cid), Some(old_record)))) => cid == old_cid && record == old_record,
            (None, None | Some((_, None, _))) => true,
            _ => false,
        };
        if unchanged {
            continue;
        }
        let (action, cid, record) = match snapshot.record {
            Some((cid, record)) => (
                if previous.is_none() {
                    Action::Create
                } else {
                    Action::Update
                },
                Some(cid),
                Some(record),
            ),
            None => (Action::Delete, None, None),
        };
        indexer
            .ingest(&[Event::SpaceRecord(SpaceRecordEvent {
                space,
                did,
                rev: snapshot.rev,
                collection: snapshot.collection.into(),
                rkey: "self".into(),
                action,
                cid,
                record,
            })])
            .await?;
        drop(indexer);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use motet_net::Policy;

    fn document(service_id: &str, endpoint: &str) -> Document {
        serde_json::from_value(json!({
            "id": "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa",
            "service": [{
                "id": service_id,
                "type": "AtprotoPersonalDataServer",
                "serviceEndpoint": endpoint,
            }],
        }))
        .expect("fixture DID document is valid")
    }

    /// A DID document cannot steer credential requests to an internal host,
    /// smuggle a URL authority, or substitute an unrelated PDS service.
    #[test]
    fn public_space_credentials_cannot_target_untrusted_url_shapes_or_private_addresses() {
        let fetcher = Fetcher::new(Policy::default()).unwrap();
        assert_eq!(
            pds_endpoint(&fetcher, &document("#atproto_pds", "https://pds.bsky.social/")).unwrap(),
            "https://pds.bsky.social"
        );
        for endpoint in [
            "https://127.0.0.1",
            "https://169.254.169.254",
            "https://2852039166",
            "https://[::1]",
            "http://pds.bsky.social",
            "https://pds.bsky.social@127.0.0.1",
            "https://pds.bsky.social/path",
            "https://pds.bsky.social/?next=127.0.0.1",
            "https://pds.bsky.social/#fragment",
        ] {
            assert!(
                pds_endpoint(&fetcher, &document("#atproto_pds", endpoint)).is_err(),
                "{endpoint}"
            );
        }
        assert!(pds_endpoint(&fetcher, &document("#other_pds", "https://pds.bsky.social")).is_err());
    }
}
