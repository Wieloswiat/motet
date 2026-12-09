//! Complete, bounded verification of one World or player repo in a members scene.

use std::fmt;
use std::io;
use std::pin::pin;
use std::time::Duration;

use atproto_dasl::{Cid, DecodeConfig, from_slice_to_json_with_config};
use atproto_identity::key::KeyData;
use atproto_lexicon::validation::ValidateFlags;
use atproto_record::tid::Tid;
use atproto_space::kem::encapsulate;
use atproto_space::mac::{
    ACCEPT_SIGNATURE_HEADER, COMMIT_HEADER, MacProfile, MacResponse, SIGNATURE_HEADER, SIGNATURE_INPUT_HEADER,
    format_mac_request,
};
use atproto_space::sync::{STAR_MEDIA_TYPE, VerifiedRecord, VerifiedRepo, VerifyRepoParams, verify_repo_star};
use atproto_space::{Commit, RecordUri, SpaceUri};
use atproto_space_client::SpaceCredentialGrant;
use futures::{Stream, StreamExt as _};
use motet_lexicons::Record as _;
use motet_lexicons::at_motet_pilot_admission::Admission;
use motet_lexicons::at_motet_pilot_closing::Closing;
use motet_lexicons::at_motet_pilot_post::Post;
use motet_lexicons::at_motet_pilot_scene::Scene;
use motet_lexicons::group_opensocial_access::Access;
use motet_net::Fetcher;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, HeaderMap};
use serde_json::Value;
use thiserror::Error;
use tokio::io::AsyncRead;
use tokio_util::io::StreamReader;
use url::Url;

use super::access::SpaceGeneration;
use super::credential;

const MAX_WIRE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STORED_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_RECORDS: usize = 4_096;
pub(super) const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Credential(#[from] credential::Error),
    #[error("not the expected members-scene audience or author")]
    Audience,
    #[error("the author's PDS or KEM key could not be verified")]
    Author,
    #[error("snapshot deadline exceeded")]
    Deadline,
    #[error("the private repo host could not be reached")]
    Transport,
    #[error("the private repo host refused the snapshot with HTTP {0}")]
    Refused(StatusCode),
    #[error("the snapshot exceeded its verification budget")]
    Limit,
    #[error("the snapshot is not a complete authentic STAR archive")]
    Archive,
    #[error("the snapshot record did not match its schema or role")]
    Record,
    #[error("the offline lexicon catalog is unavailable")]
    Catalog,
}

/// The exact verified bytes, closed over one commit. This does not confer
/// reader permission or prove that a player's record was admitted.
pub struct VerifiedSceneRepo {
    expected: SpaceGeneration,
    commit: Commit,
    records: Vec<SnapshotRecord>,
}

impl VerifiedSceneRepo {
    /// A caller-supplied generation, not a result of STAR verification.
    /// Recheck it against the authority before any future durable use.
    #[must_use]
    pub fn expected_audience(&self) -> &SpaceGeneration {
        &self.expected
    }

    #[must_use]
    pub fn commit(&self) -> &Commit {
        &self.commit
    }

    #[must_use]
    pub fn records(&self) -> &[SnapshotRecord] {
        &self.records
    }

    /// Author snapshots contain only posts, in authenticated STAR path order.
    pub(crate) fn author_post(&self, rkey: &str) -> Option<&SnapshotRecord> {
        if self.commit.repo == self.expected.space.authority {
            return None;
        }
        self.records
            .binary_search_by(|record| record.rkey.as_str().cmp(rkey))
            .ok()
            .and_then(|index| self.records.get(index))
    }
}

impl fmt::Debug for VerifiedSceneRepo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedSceneRepo").finish_non_exhaustive()
    }
}

/// One verified entry with the exact DRISL bytes the record CID covers.
pub struct SnapshotRecord {
    pub collection: String,
    pub rkey: String,
    pub cid: Cid,
    pub value: Vec<u8>,
}

impl From<VerifiedRecord> for SnapshotRecord {
    fn from(record: VerifiedRecord) -> Self {
        Self {
            collection: record.collection,
            rkey: record.rkey,
            cid: record.cid,
            value: record.value,
        }
    }
}

impl fmt::Debug for SnapshotRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotRecord").finish_non_exhaustive()
    }
}

/// The endpoint and KEM key came from the same authorized target document.
pub(super) struct RepoHost {
    pub(super) repo: String,
    pub(super) endpoint: Url,
    pub(super) kem: KeyData,
}

impl RepoHost {
    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.repo == other.repo
            && self.endpoint == other.endpoint
            && self.kem.key_type() == other.kem.key_type()
            && self.kem.bytes() == other.kem.bytes()
    }
}

pub(super) async fn fetch(
    fetcher: &Fetcher,
    host: &RepoHost,
    space: &SpaceUri,
    expected: &SpaceGeneration,
    credential: &SpaceCredentialGrant,
) -> Result<VerifiedSceneRepo, Error> {
    let author = host.repo.as_str();
    let mut url = host
        .endpoint
        .join("xrpc/com.atproto.space.getRepo")
        .map_err(|_| Error::Author)?;
    url.query_pairs_mut()
        .append_pair("space", &space.to_string())
        .append_pair("repo", author);
    fetcher.check_destination(&url).map_err(|_| Error::Author)?;
    let encapsulation = encapsulate(&host.kem).map_err(|_| Error::Author)?;
    let accept = format_mac_request(MacProfile::Commit, &encapsulation.key_share).map_err(|_| Error::Author)?;
    let signature = credential.sign(author).map_err(|_| Error::Archive)?;
    let mut request = fetcher
        .client()
        .get(url)
        .header(ACCEPT, STAR_MEDIA_TYPE)
        .header(ACCEPT_ENCODING, "identity")
        .header(ACCEPT_SIGNATURE_HEADER, accept);
    for (name, value) in signature.iter() {
        request = request.header(name, value);
    }
    let response = request.send().await.map_err(|_| Error::Transport)?;
    if response.status() != StatusCode::OK {
        return Err(Error::Refused(response.status()));
    }
    let headers = response.headers();
    if headers.get(CONTENT_TYPE).is_none_or(|value| value != STAR_MEDIA_TYPE) || headers.contains_key(CONTENT_ENCODING)
    {
        return Err(Error::Archive);
    }
    let limit = fetcher.max_response_bytes().min(MAX_WIRE_BYTES);
    if response.content_length().is_some_and(|length| length > limit) {
        return Err(Error::Limit);
    }
    let mac = commit_mac(headers)?;
    let params = VerifyRepoParams::new(
        space.to_string(),
        author,
        encapsulation.key_share,
        encapsulation.shared_secret,
        mac,
    );
    let mut over_budget = false;
    let chunks = bounded_chunks(response.bytes_stream(), limit, &mut over_budget);
    let result = verify_and_collect(pin!(StreamReader::new(chunks)), &params, space, expected).await;
    if over_budget {
        return Err(Error::Limit);
    }
    result
}

fn bounded_chunks<B: bytes::Buf, E: Into<Box<dyn std::error::Error + Send + Sync>>>(
    chunks: impl Stream<Item = Result<B, E>>,
    mut remaining: u64,
    over_budget: &mut bool,
) -> impl Stream<Item = io::Result<B>> {
    // Never use AsyncRead::take: exhausting a budget is not EOF, even if a
    // hostile peer puts a STAR end marker immediately before the extra bytes.
    chunks.map(move |chunk| {
        let chunk = chunk.map_err(io::Error::other)?;
        let length = u64::try_from(chunk.remaining()).map_err(io::Error::other)?;
        let Some(left) = remaining.checked_sub(length) else {
            *over_budget = true;
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        };
        remaining = left;
        Ok(chunk)
    })
}

async fn verify_and_collect<R: AsyncRead + Unpin>(
    reader: R,
    params: &VerifyRepoParams,
    space: &SpaceUri,
    expected: &SpaceGeneration,
) -> Result<VerifiedSceneRepo, Error> {
    let verified = verify_repo_star(reader, params).await.map_err(|_| Error::Archive)?;
    collect(verified, space, expected, MAX_RECORDS, MAX_STORED_BYTES).await
}

fn commit_mac(headers: &HeaderMap) -> Result<MacResponse, Error> {
    let mut entries = headers.get_all(COMMIT_HEADER).iter();
    let commit = entries
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or(Error::Archive)?;
    if entries.next().is_some() {
        return Err(Error::Archive);
    }
    Ok(MacResponse {
        covered: Some(commit.to_owned()),
        signature_input: Some(dictionary(headers, SIGNATURE_INPUT_HEADER)?),
        signature: Some(dictionary(headers, SIGNATURE_HEADER)?),
    })
}

fn dictionary(headers: &HeaderMap, name: &'static str) -> Result<String, Error> {
    let mut combined = String::new();
    for header in headers.get_all(name) {
        if !combined.is_empty() {
            combined.push_str(", ");
        }
        combined.push_str(header.to_str().map_err(|_| Error::Archive)?);
    }
    (!combined.is_empty()).then_some(combined).ok_or(Error::Archive)
}

async fn collect<R: AsyncRead + Unpin>(
    verified: VerifiedRepo<R>,
    space: &SpaceUri,
    expected: &SpaceGeneration,
    max_records: usize,
    mut storage_left: usize,
) -> Result<VerifiedSceneRepo, Error> {
    let VerifiedRepo {
        commit,
        records: mut incoming,
    } = verified;
    let mut records = Vec::new();
    while let Some(record) = incoming.next_record().await.map_err(|_| Error::Archive)? {
        if records.len() >= max_records || record.value.len() > atproto_space::MAX_RECORD_SIZE {
            return Err(Error::Limit);
        }
        // The byte budget on the wire and the storage budget cover different
        // things: each retained entry also has key, CID and collection storage.
        let retained = size_of::<SnapshotRecord>() + record.collection.len() + record.rkey.len() + record.value.len();
        storage_left = storage_left.checked_sub(retained).ok_or(Error::Limit)?;
        validate_record(space, &commit.repo, &record)?;
        records.push(record.into());
    }
    // `None` means the pinned reader checked the terminal marker, EOF and set digest.
    Ok(VerifiedSceneRepo {
        expected: expected.clone(),
        commit,
        records,
    })
}

fn validate_record(space: &SpaceUri, repo: &str, record: &VerifiedRecord) -> Result<(), Error> {
    let world = space.space_did.as_str();
    let scene = space.space_key.as_str();
    let collection = record.collection.as_str();
    let rkey = record.rkey.as_str();
    match (repo == world, collection) {
        (true, Access::NSID) if rkey == "self" => {}
        (true, Scene::NSID) if rkey == scene => {}
        (true, Admission::NSID | Closing::NSID) | (false, Post::NSID) if Tid::decode(rkey).is_ok() => {}
        _ => return Err(Error::Record),
    }
    let catalog = motet_lexicons::catalog().map_err(|_| Error::Catalog)?;
    let config = DecodeConfig::default().with_no_floats(true).with_int64_range_only(true);
    let value = from_slice_to_json_with_config(&record.value, config).map_err(|_| Error::Record)?;
    atproto_lexicon::validation::validate_record(collection, &value, catalog, ValidateFlags::empty())
        .map_err(|_| Error::Record)?;
    validate_audience(space, collection, &value)
}

fn validate_audience(space: &SpaceUri, collection: &str, value: &Value) -> Result<(), Error> {
    let world = space.space_did.as_str();
    if collection == Access::NSID && value.get("public").and_then(Value::as_bool) == Some(true) {
        return Err(Error::Audience);
    }
    if matches!(collection, Post::NSID | Admission::NSID | Closing::NSID)
        && text(value, "scene")? != space.space_key.as_str()
    {
        return Err(Error::Audience);
    }
    match collection {
        Post::NSID => {
            // Characters can be public records. A private character record is
            // not a collection this scene modality can carry.
            if text(value, "world")? != world
                || value
                    .get("character")
                    .and_then(Value::as_str)
                    .is_some_and(|uri| !uri.starts_with("at://"))
            {
                return Err(Error::Audience);
            }
            if let Some(reply) = value.get("reply") {
                check_ref(space, reply, Post::NSID, None)?;
            }
        }
        Admission::NSID => check_ref(space, field(value, "post")?, Post::NSID, Some(text(value, "author")?))?,
        Closing::NSID => {
            check_ref(space, field(value, "post")?, Post::NSID, None)?;
            check_ref(space, field(value, "admission")?, Admission::NSID, Some(world))?;
        }
        _ => {}
    }
    Ok(())
}

fn check_ref(space: &SpaceUri, reference: &Value, collection: &str, author: Option<&str>) -> Result<(), Error> {
    let raw = text(reference, "uri")?;
    let uri = RecordUri::parse(raw).map_err(|_| Error::Audience)?;
    if &uri.space != space
        || uri.to_string() != raw
        || uri.collection != collection
        || (collection == Post::NSID && uri.author_did == space.space_did)
        || author.is_some_and(|did| did != uri.author_did)
        || Tid::decode(&uri.rkey).is_err()
        || text(reference, "cid")?.parse::<Cid>().is_err()
    {
        return Err(Error::Audience);
    }
    Ok(())
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, Error> {
    value.get(key).ok_or(Error::Record)
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, Error> {
    field(value, key)?.as_str().ok_or(Error::Record)
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::verified_fixture;
