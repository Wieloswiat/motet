//! Restricted object storage for a verified private scene repo. This module
//! never appends the archive, applies projections, or grants reader access.

use std::fmt;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use bytes::{BufMut as _, Bytes, BytesMut};
use futures::StreamExt as _;
use motet_log::Seq;
use motet_spaces::SpaceId;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt as _, PutMode, PutOptions};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::private_spaces::access::SpaceGeneration;
use crate::private_spaces::snapshot::VerifiedSceneRepo;

mod envelope;
mod evidence;
use envelope::{DataKey, Sealer};
use evidence::WorldDecision;

const MAX_RECORD_BYTES: usize = 1024 * 1024;
const MAX_EVIDENCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_WRAPPED_BYTES: usize = 4096;
const ENVELOPE_HEADROOM: usize = 128;

#[derive(Debug, Error)]
pub enum PrivateArchiveError {
    #[error("verified snapshot is not the expected private repo incarnation")]
    Scope,
    #[error("protected archive object exceeded its size limit")]
    Limit,
    #[error("could not generate protected archive key material")]
    Random,
    #[error("could not authenticate the protected archive envelope")]
    Envelope,
    #[error("protected archive object could not be written")]
    Write,
    #[error("protected archive object is unavailable")]
    Read,
}

/// The ordinary archive may store this locator and nothing about its audience.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Locator([u8; 16]);

impl Locator {
    fn random() -> Result<Self, PrivateArchiveError> {
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| PrivateArchiveError::Random)?;
        Ok(Self(id))
    }

    fn path(self, prefix: &str) -> Path {
        Path::from(prefix).join(URL_SAFE_NO_PAD.encode(self.0))
    }
}

/// A trusted coordinator's current scene and author. This is not a request DTO.
/// Its generation must be checked at the single writer before calling `stage`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoScope {
    pub(crate) space: SpaceId,
    pub(crate) generation: u64,
    pub(crate) repo: String,
}

impl fmt::Debug for RepoScope {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("RepoScope").finish_non_exhaustive()
    }
}

impl RepoScope {
    pub(crate) fn for_job(audience: &SpaceGeneration, repo: &str) -> Self {
        Self {
            space: audience.space.clone(),
            generation: audience.generation,
            repo: repo.into(),
        }
    }

    fn check(&self, snapshot: &VerifiedSceneRepo) -> Result<(), PrivateArchiveError> {
        let approved = snapshot.expected_audience();
        if approved.space != self.space
            || approved.generation != self.generation
            || snapshot.commit().repo != self.repo
            || snapshot.commit().space != self.space.space_ref()
        {
            return Err(PrivateArchiveError::Scope);
        }
        Ok(())
    }
}

/// Requires an explicitly supplied restricted store and an independent external
/// archive master. It cannot be constructed from public archive settings.
pub struct PrivateStore {
    store: Arc<dyn ObjectStore>,
    namespace: [u8; 32],
    sealer: Sealer,
}

impl fmt::Debug for PrivateStore {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PrivateStore").finish_non_exhaustive()
    }
}

/// Private metadata only. Payload bytes and titles are never embedded here.
#[derive(Serialize, Deserialize)]
pub struct SnapshotEvidence {
    pub(crate) rev: String,
    pub(crate) digest: [u8; 32],
    pub(crate) versions: Vec<ArchivedRecord>,
}

impl fmt::Debug for SnapshotEvidence {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("SnapshotEvidence").finish_non_exhaustive()
    }
}

/// Canonical record address and exact CID inside its parent evidence scope.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecordPin {
    pub collection: String,
    pub rkey: String,
    pub cid: String,
}

#[derive(Serialize, Deserialize)]
pub struct ArchivedRecord {
    pub(crate) pin: RecordPin,
    pub(crate) payload: Locator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<WorldDecision>,
}

impl fmt::Debug for ArchivedRecord {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ArchivedRecord").finish_non_exhaustive()
    }
}

/// Uncommitted private objects. Only the canonical log can publish the locator.
#[derive(Debug)]
pub struct StagedSnapshot {
    locator: Locator,
    created: Vec<Path>,
}

impl StagedSnapshot {
    #[must_use]
    pub const fn locator(&self) -> Locator {
        self.locator
    }
}

impl PrivateStore {
    #[must_use]
    pub fn new(restricted_store: Arc<dyn ObjectStore>, namespace: [u8; 32], master: Zeroizing<[u8; 32]>) -> Self {
        Self {
            store: restricted_store,
            namespace,
            sealer: Sealer::new(master),
        }
    }

    /// Write complete evidence and its separately erasable record versions.
    /// Nothing becomes reachable by replay until the caller appends the locator.
    pub async fn stage(
        &self,
        seq: Seq,
        scope: &RepoScope,
        snapshot: &VerifiedSceneRepo,
    ) -> Result<StagedSnapshot, PrivateArchiveError> {
        scope.check(snapshot)?;
        if snapshot
            .records()
            .iter()
            .any(|record| record.value.len() > MAX_RECORD_BYTES)
        {
            return Err(PrivateArchiveError::Limit);
        }
        let digest = snapshot
            .commit()
            .data
            .as_slice()
            .try_into()
            .map_err(|_| PrivateArchiveError::Envelope)?;
        let mut stage = StagedSnapshot {
            locator: Locator::random()?,
            created: Vec::new(),
        };
        if let Err(error) = self.write_snapshot(seq, scope, snapshot, digest, &mut stage).await {
            self.abandon(stage).await;
            return Err(error);
        }
        Ok(stage)
    }

    async fn write_snapshot(
        &self,
        seq: Seq,
        scope: &RepoScope,
        snapshot: &VerifiedSceneRepo,
        digest: [u8; 32],
        stage: &mut StagedSnapshot,
    ) -> Result<(), PrivateArchiveError> {
        let versions: Vec<_> = snapshot
            .records()
            .iter()
            .map(|record| {
                Ok(ArchivedRecord {
                    pin: RecordPin {
                        collection: record.collection.clone(),
                        rkey: record.rkey.clone(),
                        cid: record.cid.to_string(),
                    },
                    payload: Locator::random()?,
                    decision: WorldDecision::from_record(record)?,
                })
            })
            .collect::<Result<_, PrivateArchiveError>>()?;
        let evidence = SnapshotEvidence {
            rev: snapshot.commit().rev.clone(),
            digest,
            versions,
        };
        let locator = stage.locator;
        let packed = self.seal_evidence(seq, locator, scope, &evidence)?;
        for (archived, record) in evidence.versions.iter().zip(snapshot.records()) {
            self.write_payload(scope, archived, &record.value, stage).await?;
        }
        self.put(stage, locator.path("evidence"), packed).await
    }

    fn seal_evidence(
        &self,
        seq: Seq,
        locator: Locator,
        scope: &RepoScope,
        evidence: &SnapshotEvidence,
    ) -> Result<Bytes, PrivateArchiveError> {
        let plain = Zeroizing::new(serde_json::to_vec(evidence).map_err(|_| PrivateArchiveError::Envelope)?);
        if plain.len() > MAX_EVIDENCE_BYTES {
            return Err(PrivateArchiveError::Limit);
        }
        let key = DataKey::generate()?;
        let wrapped = self
            .sealer
            .wrap(&key, &self.context("evidence-key", locator, &seq)?, scope)?;
        let sealed = key.seal(&self.context("evidence", locator, &(seq, scope))?, &plain)?;
        pack(&wrapped, &sealed)
    }

    async fn write_payload(
        &self,
        scope: &RepoScope,
        record: &ArchivedRecord,
        plain: &[u8],
        stage: &mut StagedSnapshot,
    ) -> Result<(), PrivateArchiveError> {
        let key = DataKey::generate()?;
        let id = record.payload;
        let identity = (scope, &record.pin);
        let sealed = key.seal(&self.context("payload", id, &identity)?, plain)?;
        let wrapped = self
            .sealer
            .wrap(&key, &self.context("payload-key", id, &identity)?, &())?;
        self.put(stage, id.path("payload"), sealed).await?;
        self.put(stage, id.path("keys"), wrapped).await
    }

    /// Open the exact evidence envelope named at this position in the canonical
    /// archive. Only that position and the opaque locator are known on rebuild.
    pub async fn read_evidence(
        &self,
        seq: Seq,
        id: Locator,
    ) -> Result<(RepoScope, SnapshotEvidence), PrivateArchiveError> {
        let envelope = self
            .get(
                id.path("evidence"),
                MAX_EVIDENCE_BYTES + MAX_WRAPPED_BYTES + ENVELOPE_HEADROOM,
            )
            .await?;
        let (wrapped, sealed) = unpack(&envelope)?;
        let (key, scope): (_, RepoScope) = self.sealer.unwrap(&self.context("evidence-key", id, &seq)?, wrapped)?;
        let plain = Zeroizing::new(key.open(&self.context("evidence", id, &(seq, &scope))?, sealed)?);
        if plain.len() > MAX_EVIDENCE_BYTES {
            return Err(PrivateArchiveError::Limit);
        }
        let evidence = serde_json::from_slice(&plain).map_err(|_| PrivateArchiveError::Envelope)?;
        Ok((scope, evidence))
    }

    /// Opening a version authenticates the scope and CID from its evidence. A
    /// missing body or wrapped key is an error, not evidence of erasure.
    pub async fn read_payload(
        &self,
        scope: &RepoScope,
        record: &ArchivedRecord,
    ) -> Result<Vec<u8>, PrivateArchiveError> {
        let id = record.payload;
        let identity = (scope, &record.pin);
        let wrapped = self.get(id.path("keys"), MAX_WRAPPED_BYTES).await?;
        let (key, ()): (_, ()) = self
            .sealer
            .unwrap(&self.context("payload-key", id, &identity)?, &wrapped)?;
        let sealed = self
            .get(id.path("payload"), MAX_RECORD_BYTES + ENVELOPE_HEADROOM)
            .await?;
        let plain = key.open(&self.context("payload", id, &identity)?, &sealed)?;
        if plain.len() > MAX_RECORD_BYTES {
            return Err(PrivateArchiveError::Limit);
        }
        if atproto_dasl::cid::compute_cid(&plain).to_string() != record.pin.cid {
            return Err(PrivateArchiveError::Envelope);
        }
        Ok(plain)
    }

    /// Use only if this locator is definitively not committed. An ambiguous
    /// archive append must retain its dependencies until resolved.
    pub async fn abandon(&self, stage: StagedSnapshot) {
        for path in stage.created.into_iter().rev() {
            if self.store.delete(&path).await.is_err() {
                tracing::warn!("unreferenced private archive object could not be cleaned up");
            }
        }
    }

    fn context(&self, kind: &str, id: Locator, detail: &impl Serialize) -> Result<Vec<u8>, PrivateArchiveError> {
        serde_json::to_vec(&("motet-private-archive-v1", kind, self.namespace, id, detail))
            .map_err(|_| PrivateArchiveError::Envelope)
    }

    async fn put(&self, stage: &mut StagedSnapshot, path: Path, value: Bytes) -> Result<(), PrivateArchiveError> {
        let options = PutOptions {
            mode: PutMode::Create,
            ..PutOptions::default()
        };
        match self.store.put_opts(&path, value.clone().into(), options).await {
            Ok(_) => {
                stage.created.push(path);
                Ok(())
            }
            Err(object_store::Error::AlreadyExists { .. }) => Err(PrivateArchiveError::Write),
            Err(_) => {
                // A failed call can already have landed. Never delete an
                // existing object if its bytes are not ours.
                if self
                    .get(path.clone(), value.len())
                    .await
                    .is_ok_and(|found| found == value)
                {
                    stage.created.push(path);
                }
                Err(PrivateArchiveError::Write)
            }
        }
    }

    async fn get(&self, path: Path, limit: usize) -> Result<Bytes, PrivateArchiveError> {
        let response = self.store.get(&path).await.map_err(|_| PrivateArchiveError::Read)?;
        let length = usize::try_from(response.meta.size).map_err(|_| PrivateArchiveError::Limit)?;
        if length > limit {
            return Err(PrivateArchiveError::Limit);
        }
        let mut out = BytesMut::with_capacity(length);
        let mut chunks = response.into_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(|_| PrivateArchiveError::Read)?;
            if chunk.len() > limit.saturating_sub(out.len()) {
                return Err(PrivateArchiveError::Limit);
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out.freeze())
    }
}

fn pack(wrapped: &[u8], sealed: &[u8]) -> Result<Bytes, PrivateArchiveError> {
    if wrapped.len() > MAX_WRAPPED_BYTES {
        return Err(PrivateArchiveError::Limit);
    }
    let wrap_len = u32::try_from(wrapped.len()).map_err(|_| PrivateArchiveError::Limit)?;
    let mut blob = BytesMut::with_capacity(4 + wrapped.len() + sealed.len());
    blob.put_u32(wrap_len);
    blob.extend_from_slice(wrapped);
    blob.extend_from_slice(sealed);
    Ok(blob.freeze())
}

fn unpack(envelope: &[u8]) -> Result<(&[u8], &[u8]), PrivateArchiveError> {
    let (size, rest) = envelope.split_at_checked(4).ok_or(PrivateArchiveError::Envelope)?;
    let size = u32::from_be_bytes(size.try_into().map_err(|_| PrivateArchiveError::Envelope)?);
    let size = usize::try_from(size).map_err(|_| PrivateArchiveError::Limit)?;
    if size > MAX_WRAPPED_BYTES {
        return Err(PrivateArchiveError::Limit);
    }
    rest.split_at_checked(size).ok_or(PrivateArchiveError::Envelope)
}

#[cfg(test)]
mod tests;
