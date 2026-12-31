//! Reading records back from their authors' PDSes.
//!
//! Every request goes through `motet-net`'s hardened fetcher: the PDS
//! endpoint comes from a DID document someone else controls, so it is
//! exactly the SSRF surface that fetcher exists for.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use atproto_dasl::cid::{DaslCid, RAW_CODEC, compute_cid};
use atproto_identity::key::KeyData;
use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use atproto_identity::validation::validate_service_endpoint;
use atproto_space::RecordUri;
use atproto_space_client::{KemKeySource, SpaceAccess, SpaceClientError, SpaceCredentialGrant, kem_key_from_document};
use motet_lexicons::{Record, at_motet_pilot_post::Post};
use motet_net::Fetcher;
use motet_rules::{Cid, Did, SceneId, StrongRef};
use serde::Deserialize;
use serde_json::Value;

use crate::admission::{EditProof, FetchError, Fetched, PublicFields, Records};

/// Read each post from the PDS the author's DID document names.
#[derive(Clone)]
pub struct Pds {
    fetcher: Fetcher,
    resolver: Arc<dyn IdentityResolver>,
}

impl std::fmt::Debug for Pds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pds")
            .field("fetcher", &self.fetcher)
            .finish_non_exhaustive()
    }
}

impl Pds {
    pub fn new(fetcher: Fetcher, resolver: Arc<dyn IdentityResolver>) -> Self {
        Self { fetcher, resolver }
    }
}

// The endpoint and KEM key must come from the same DID document. A failed
// MAC cannot trigger a second request to an endpoint for a different key.
pub(crate) struct PrivateTarget {
    pub(crate) endpoint: String,
    author: String,
    kem: KeyData,
}

#[async_trait]
impl KemKeySource for PrivateTarget {
    async fn kem_key(&self, did: &str, refresh: bool) -> anyhow::Result<KeyData> {
        anyhow::ensure!(!refresh && did == self.author, "not the pinned repo key");
        Ok(self.kem.clone())
    }
}

// Deliberately keep only categories. SDK error fields can carry URLs, tokens,
// arbitrary remote error text or content from the private record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivateReadFailure {
    IdentityUnavailable,
    InvalidRepoOrigin,
    MissingKemKey,
    TransportUnavailable,
    RepoRefused,
    UnverifiedMac,
    UnverifiedResponse,
    ChangedVersion,
    InvalidRecord,
    AttemptExpired,
    Invariant,
}

impl From<SpaceClientError> for PrivateReadFailure {
    fn from(error: SpaceClientError) -> Self {
        match error {
            SpaceClientError::Transport { .. } => Self::TransportUnavailable,
            SpaceClientError::Refused { .. } => Self::RepoRefused,
            SpaceClientError::InvalidSpaceMac { .. }
            | SpaceClientError::MissingMac { .. }
            | SpaceClientError::MacMismatch { .. }
            // The pinned client attempts a key refresh after a MAC mismatch;
            // this target refuses refresh rather than contacting another host.
            | SpaceClientError::KemKeyUnavailable { .. } => Self::UnverifiedMac,
            SpaceClientError::Signing { .. } | SpaceClientError::InvalidHost { .. }
            | SpaceClientError::InvalidSpaceUri { .. } | SpaceClientError::InvalidCredential { .. }
            | SpaceClientError::InvalidRequest { .. } => Self::Invariant,
            _ => Self::UnverifiedResponse,
        }
    }
}

pub(crate) fn unique_endpoint(document: &Document) -> Option<&str> {
    let mut services = document.service.iter().filter(|service| {
        service.id == "#atproto_pds" || service.id.strip_prefix(&document.id) == Some("#atproto_pds")
    });
    let service = services.next()?;
    if services.next().is_some() || service.r#type.as_str() != Some("AtprotoPersonalDataServer") {
        return None;
    }
    service.service_endpoint.as_uri()
}

impl Pds {
    pub(crate) async fn private_target(&self, author: &str) -> Result<PrivateTarget, PrivateReadFailure> {
        let document = self
            .resolver
            .resolve(author)
            .await
            .map_err(|_| PrivateReadFailure::IdentityUnavailable)?;
        let invalid = PrivateReadFailure::InvalidRepoOrigin;
        if document.id != author {
            return Err(invalid);
        }
        let endpoint = unique_endpoint(&document).ok_or(invalid)?;
        let url = url::Url::parse(endpoint).map_err(|_| invalid)?;
        if !self.fetcher.allows_private_network() {
            validate_service_endpoint(endpoint).map_err(|_| invalid)?;
        }
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid);
        }
        self.fetcher.check_destination(&url).map_err(|_| invalid)?;
        Ok(PrivateTarget {
            endpoint: endpoint.trim_end_matches('/').to_owned(),
            author: author.to_owned(),
            kem: kem_key_from_document(&document).map_err(|_| PrivateReadFailure::MissingKemKey)?,
        })
    }

    /// Only a response authenticated for the exact URI can report a changed version.
    pub(crate) async fn verify_private(
        &self,
        target: &PrivateTarget,
        uri: &RecordUri,
        cid: &atproto_dasl::Cid,
        grant: &SpaceCredentialGrant,
        remaining: Duration,
    ) -> Result<Fetched, PrivateReadFailure> {
        if target.author != uri.author_did
            || grant.claims.sub != uri.space.to_string()
            || grant.claims.iss != uri.space.space_did
        {
            return Err(PrivateReadFailure::Invariant);
        }
        let mut access = SpaceAccess::credential(self.fetcher.client(), &target.endpoint, grant).with_kem_keys(target);
        access.limits.timeout = remaining.min(Duration::from_secs(5));
        access.limits.max_response_bytes = self.fetcher.max_response_bytes().min(1024 * 1024);
        let record =
            atproto_space_client::get_record(access, &uri.space, &uri.author_did, Post::NSID, &uri.rkey).await?;
        // The SDK verifies the exact URI, record MAC and content CID. This
        // extra comparison pins the version the caller actually asked for.
        let proven_cid = record
            .cid
            .parse::<atproto_dasl::Cid>()
            .map_err(|_| PrivateReadFailure::Invariant)?;
        if proven_cid != *cid {
            return Err(PrivateReadFailure::ChangedVersion);
        }
        if ["previousAdmission", "images", "mentions"]
            .iter()
            .any(|key| record.value.get(key).is_some())
            || record.value.get("$type").and_then(serde_json::Value::as_str) != Some(Post::NSID)
            || record.value.get("world").and_then(serde_json::Value::as_str) != Some(uri.space.space_did.as_str())
            || record.value.get("scene").and_then(serde_json::Value::as_str) != Some(uri.space.space_key.as_str())
        {
            return Err(PrivateReadFailure::InvalidRecord);
        }
        let bytes = crate::repo::record_from_json(&record.value).map_err(|_| PrivateReadFailure::InvalidRecord)?;
        crate::repo::validate_record(Post::NSID, &uri.rkey, &bytes).map_err(|error| match error {
            crate::repo::RepoError::Catalog(_) | crate::repo::RepoError::UnknownCollection(_) => {
                PrivateReadFailure::Invariant
            }
            _ => PrivateReadFailure::InvalidRecord,
        })?;
        let post = decode_post(record.value).ok_or(PrivateReadFailure::InvalidRecord)?;
        Ok(fetched(post, &uri.author_did, record.cid))
    }
}

fn decode_post(value: Value) -> Option<Post> {
    // Serde treats an explicit null as omission for optional fields.
    if ["roll", "previousAdmission", "images", "mentions", "npc", "rollPrompt"]
        .iter()
        .any(|key| value.get(key).is_some_and(Value::is_null))
        || value.get("npc").is_some_and(|npc| {
            value.get("character").is_some_and(Value::is_null)
                || value.get("memberCharacter").is_some_and(Value::is_null)
                || npc.get("cid").is_some_and(Value::is_null)
                || npc.get("revision").is_some_and(Value::is_null)
        })
    {
        return None;
    }
    let post: Post = serde_json::from_value(value).ok()?;
    if let Some(roll) = &post.roll
        && (!roll.is_simple()
            || post.body.trim().is_empty()
            || !matches!(post.register.as_str(), "in-character" | "out-of-character"))
    {
        return None;
    }
    if post.images.as_ref().is_some_and(|images| {
        images.iter().any(|entry| {
            let blob = &entry.image;
            entry.alt.trim().is_empty()
                || blob.kind != "blob"
                || blob.mime_type != "image/jpeg"
                || !(1..=240_000).contains(&blob.size)
                || !blob
                    .reference
                    .link
                    .parse::<DaslCid>()
                    .is_ok_and(|cid| cid.codec() == RAW_CODEC)
        })
    }) {
        return None;
    }
    Some(post)
}

// Do not carry private prose or arbitrary extension fields into the writer.
fn fetched(post: Post, author: &str, cid: String) -> Fetched {
    Fetched {
        cid: Cid::new(cid),
        author: Did::new(author),
        world: Did::new(post.world),
        scene: SceneId::new(post.scene),
        register: post.register,
        character: post.character,
        member_character: post.member_character,
        roll: post.roll,
        public: PublicFields {
            npc: post.npc.map(Box::new),
            roll_prompt: post.roll_prompt,
            ..PublicFields::default()
        },
    }
}

// Compare the raw data model, never a round trip through generated types:
// an unknown field, explicit null or nested link is part of the proof too.
fn unchanged_fields(record: &mut Value) -> Option<Cid> {
    let fields = record.as_object_mut()?;
    let changed = ["body", "roll", "previousAdmission"].map(|key| fields.remove_entry(key));
    let bytes = crate::repo::record_from_json(record).ok()?;
    record.as_object_mut()?.extend(changed.into_iter().flatten());
    Some(Cid::new(compute_cid(&bytes).to_string()))
}

impl EditProof {
    pub(crate) fn from_previous(previous: StrongRef, replaces: &Cid, mut record: Value) -> Option<Self> {
        let bytes = crate::repo::record_from_json(&record).ok()?;
        if compute_cid(&bytes).to_string() != replaces.as_str() {
            return None;
        }
        Some(Self {
            previous,
            unchanged: unchanged_fields(&mut record)?,
        })
    }
}

fn pin(reference: motet_lexicons::com_atproto_repo_strongref::StrongRef) -> StrongRef {
    StrongRef::new(motet_rules::RecordUri::new(reference.uri), Cid::new(reference.cid))
}

impl Fetched {
    /// Check the full public post at its pinned address, not just the PDS’s claimed CID.
    #[must_use]
    pub fn public_post(post: &StrongRef, value: Value) -> Option<Self> {
        let (author, collection, rkey) = split_at_uri(post.uri.as_str())?;
        if collection != Post::NSID {
            return None;
        }
        verified_public_post(author, rkey, post.cid.as_str(), value)
    }
}

fn verified_public_post(author: &str, rkey: &str, cid: &str, mut value: Value) -> Option<Fetched> {
    if value.get("$type").and_then(Value::as_str) != Some(Post::NSID) {
        return None;
    }
    let bytes = crate::repo::record_from_json(&value).ok()?;
    if compute_cid(&bytes).to_string() != cid {
        return None;
    }
    crate::repo::validate_record(Post::NSID, rkey, &bytes).ok()?;
    let (mut post, edit) = if value.get("previousAdmission").is_some() {
        let unchanged = unchanged_fields(&mut value)?;
        let mut post = decode_post(value)?;
        let previous = post.previous_admission.take()?;
        if !previous.extra.is_empty() || post.body.trim().is_empty() {
            return None;
        }
        let edit = EditProof {
            previous: pin(previous),
            unchanged,
        };
        (post, Some(edit))
    } else {
        (decode_post(value)?, None)
    };
    let reply = post.reply.take().map(pin);
    let mentions = post.mentions.take().unwrap_or_default();
    let mut verified = fetched(post, author, cid.to_owned());
    verified.public.edit = edit;
    verified.public.reply = reply;
    verified.public.mentions = mentions;
    Some(verified)
}

#[derive(Deserialize)]
struct GetRecord {
    uri: String,
    cid: String,
    value: Value,
}

impl GetRecord {
    fn public_post(self, uri: &str, author: &str, rkey: &str) -> Option<Fetched> {
        if self.uri != uri {
            return None;
        }
        verified_public_post(author, rkey, &self.cid, self.value)
    }
}

#[derive(Deserialize)]
struct XrpcError {
    error: String,
}

impl Pds {
    pub(crate) async fn public_record(
        &self,
        did: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<Option<Vec<u8>>, FetchError> {
        let unavailable = |e: &dyn std::fmt::Display| FetchError::Unavailable(e.to_string());
        let document = self.resolver.resolve(did).await.map_err(|e| unavailable(&e))?;
        if document.id != did {
            return Err(unavailable(&"the DID document names another account"));
        }
        let pds = document
            .pds_endpoints()
            .first()
            .map(|s| s.trim_end_matches('/').to_owned())
            .ok_or_else(|| unavailable(&"the DID document names no PDS"))?;
        let mut url =
            url::Url::parse(&format!("{pds}/xrpc/com.atproto.repo.getRecord")).map_err(|e| unavailable(&e))?;
        url.query_pairs_mut()
            .append_pair("repo", did)
            .append_pair("collection", collection)
            .append_pair("rkey", rkey);
        let response = self.fetcher.get(url.as_str()).await.map_err(|e| unavailable(&e))?;
        if !response.status.is_success() {
            // atproto answers a missing record with 400 RecordNotFound; any
            // other failure says nothing about whether the record exists.
            let not_found =
                serde_json::from_slice::<XrpcError>(&response.body).is_ok_and(|e| e.error == "RecordNotFound");
            return if not_found {
                Ok(None)
            } else {
                Err(unavailable(&response.status))
            };
        }
        Ok(Some(response.body))
    }
}

impl Records for Pds {
    fn pds(&self) -> Option<&Self> {
        Some(self)
    }

    async fn fetch(&self, post: &StrongRef) -> Result<Option<Fetched>, FetchError> {
        let Some((did, collection, rkey)) = split_at_uri(post.uri.as_str()) else {
            return Ok(None);
        };
        if collection != Post::NSID {
            return Ok(None);
        }
        let Some(body) = self.public_record(did, collection, rkey).await? else {
            return Ok(None);
        };
        let record: GetRecord = serde_json::from_slice(&body).map_err(|e| FetchError::Unavailable(e.to_string()))?;
        record
            .public_post(post.uri.as_str(), did, rkey)
            .map(Some)
            .ok_or_else(|| FetchError::Unavailable("invalid post read-back".into()))
    }
}

/// `at://did/collection/rkey` into its three parts. Validation proper (DID
/// and NSID syntax) is `atproto-record`'s job at ingest; this only refuses
/// anything that isn't the three-part shape.
pub(crate) fn split_at_uri(uri: &str) -> Option<(&str, &str, &str)> {
    let mut parts = uri.strip_prefix("at://")?.split('/');
    let did = parts.next().filter(|d| d.starts_with("did:"))?;
    let collection = parts.next().filter(|c| !c.is_empty())?;
    let rkey = parts.next().filter(|r| !r.is_empty())?;
    parts.next().is_none().then_some((did, collection, rkey))
}

#[cfg(test)]
mod tests {
    use atproto_record::tid::Tid;
    use serde_json::json;

    use super::*;

    /// A PDS can echo any requested CID. Catches trusting its claim, hashing
    /// only known fields, or ignoring a result supplied by the author.
    #[test]
    fn public_roll_requires_the_entire_pinned_post_and_a_plain_request() {
        let author = "did:web:author.example";
        let rkey = Tid::new().to_string();
        let uri = format!("at://{author}/{}/{rkey}", Post::NSID);
        let post = json!({
            "$type": Post::NSID, "world":"did:plc:ewvi7nxzyoun6zhxrhs64oiz", "scene":"scene",
            "register":"in-character", "body":"I jump.", "createdAt":"2026-10-26T00:00:00Z",
            "roll":{"count":1,"sides":20,"modifier":0}, "extension":"kept"
        });
        let verify = |original: &Value, response_uri: &str, value: Value| {
            let cid = atproto_dasl::cid::compute_cid(&crate::repo::record_from_json(original).unwrap()).to_string();
            let response = GetRecord {
                uri: response_uri.to_owned(),
                cid,
                value,
            };
            response.public_post(&uri, author, &rkey)
        };
        let fetched = verify(&post, &uri, post.clone()).expect("valid pin");
        assert_eq!(serde_json::to_value(fetched.roll).unwrap(), post["roll"]);
        assert!(verify(&post, "at://other", post.clone()).is_none());
        let mut plain = post.clone();
        plain.as_object_mut().unwrap().remove("roll");
        assert!(verify(&post, &uri, plain.clone()).is_none());
        assert!(verify(&plain, "at://other", plain.clone()).is_none());
        let fetched = verify(&plain, &uri, plain.clone()).expect("valid plain post");
        assert!(fetched.roll.is_none());
        assert_eq!(fetched.register, "in-character");
        let mut aside = plain.clone();
        aside["register"] = json!("out-of-character");
        assert!(verify(&plain, &uri, aside.clone()).is_none());
        let aside = verify(&aside, &uri, aside.clone()).expect("valid aside");
        assert_eq!(aside.register, "out-of-character");
        for path in ["/extension", "/body", "/roll/sides"] {
            let mut altered = post.clone();
            *altered.pointer_mut(path).unwrap() = if path == "/roll/sides" {
                json!(6)
            } else {
                json!("changed")
            };
            assert!(verify(&post, &uri, altered).is_none());
        }
        for (field, invalid) in [
            ("body", json!(" \n")),
            ("register", json!("unknown")),
            ("roll", Value::Null),
            ("roll", json!({"count":0,"sides":20,"modifier":0})),
            (
                "roll",
                json!({"count":1,"sides":20,"modifier":0,"faces":[20],"total":20}),
            ),
        ] {
            let mut malformed = post.clone();
            malformed[field] = invalid;
            assert!(verify(&malformed, &uri, malformed.clone()).is_none());
        }
    }
}
