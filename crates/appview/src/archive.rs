//! The archive: every verified event, appended to a bucket before
//! PostgreSQL applies it.
//!
//! It is what makes projections disposable. "Rebuild gives the same
//! projections" means replaying this archive, with no network access, gives
//! the tables the live indexer built. It is trusted, not proof: Tap delivers
//! verified records as JSON, not signed commits, so the archive rebuilds a
//! deployment that trusts its own ingestion.
//!
//! One indexer writes the archive at a time; the log's fencing makes sure of
//! it. Segments are group-committed batches of events.

use std::sync::Arc;

use bytes::Bytes;
use motet_log::{AppendError, Log, ReadError, Reconciled, Seq, Writer};
use object_store::ObjectStore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::event::Event;

pub mod private;

/// The segment format this code writes and reads.
pub const FORMAT: u32 = 1;
const PRIVATE_FORMAT: u32 = 2;
const SELECTIVE_FORMAT: u32 = 3;

#[derive(Serialize, Deserialize)]
struct Segment {
    format: u32,
    events: Vec<Event>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivateSegment {
    format: u32,
    evidence: private::Locator,
}

pub(crate) enum ArchivedBatch {
    Public(Vec<Event>),
    Private(private::Locator),
    Selective(private::Locator),
}

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("another indexer writes this archive (fenced at {0})")]
    Fenced(Seq),
    #[error("segment {0} may or may not be durable; restart the indexer")]
    Unresolved(Seq),
    #[error("the batch was not written")]
    NotWritten,
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error("segment {0} contains a private archive reference")]
    PrivateReference(Seq),
    #[error("segment {0} needs a configured protected archive store")]
    PrivateUnavailable(Seq),
    #[error("segment {seq} can't be read: {reason}")]
    Corrupt { seq: Seq, reason: String },
}

/// Read access to the archive, for rebuilds and catch-up.
#[derive(Clone, Debug)]
pub struct Archive {
    log: Log,
    private: Option<Arc<private::PrivateStore>>,
}

impl Archive {
    pub fn new(store: Arc<dyn ObjectStore>, prefix: &str) -> Self {
        Self {
            log: Log::new(store, prefix),
            private: None,
        }
    }

    /// Explicit in-process construction. Public archive settings cannot supply
    /// private credentials or become a fallback for missing private storage.
    #[must_use]
    pub fn with_private_store(mut self, store: Arc<private::PrivateStore>) -> Self {
        self.private = Some(store);
        self
    }

    pub(crate) fn private_store(&self) -> Option<&Arc<private::PrivateStore>> {
        self.private.as_ref()
    }

    /// Read public-only history. Encountering a private position is an error,
    /// not an instruction to skip it and expose later positions.
    pub async fn read_from(&self, from: Seq) -> Result<Vec<(Seq, Vec<Event>)>, ArchiveError> {
        self.batches_from(from)
            .await?
            .into_iter()
            .map(|(seq, batch)| match batch {
                ArchivedBatch::Public(events) => Ok((seq, events)),
                ArchivedBatch::Private(_) | ArchivedBatch::Selective(_) => Err(ArchiveError::PrivateReference(seq)),
            })
            .collect()
    }

    pub(crate) async fn batches_from(&self, from: Seq) -> Result<Vec<(Seq, ArchivedBatch)>, ArchiveError> {
        self.log
            .read_from(from)
            .await?
            .into_iter()
            .map(|(seq, bytes)| Ok((seq, decode(seq, &bytes)?)))
            .collect()
    }

    /// Takes over as the archive's only writer.
    pub async fn writer(&self) -> Result<ArchiveWriter, ArchiveError> {
        Ok(ArchiveWriter {
            writer: self.log.writer().await?,
        })
    }
}

#[derive(Debug)]
pub struct ArchiveWriter {
    writer: Writer,
}

impl ArchiveWriter {
    /// Makes `events` durable as one segment and returns its position. Only
    /// then may they be applied and acknowledged to Tap.
    ///
    /// # Panics
    ///
    /// Panics only if an event cannot serialize to JSON. Event fields are
    /// strings, booleans and JSON values, and contain no non-string map keys
    /// or custom serializers that could reject a value.
    pub async fn append(&mut self, events: &[Event]) -> Result<Seq, ArchiveError> {
        #[derive(Serialize)]
        struct SegmentRef<'a> {
            format: u32,
            events: &'a [Event],
        }
        let bytes =
            Bytes::from(serde_json::to_vec(&SegmentRef { format: FORMAT, events }).expect("events always serialize"));
        self.append_encoded(bytes).await
    }

    pub(crate) fn next(&self) -> Seq {
        self.writer.next()
    }

    pub(crate) async fn append_private(&mut self, evidence: private::Locator) -> Result<Seq, ArchiveError> {
        self.append_protected(PRIVATE_FORMAT, evidence).await
    }

    pub(crate) async fn append_selective(&mut self, evidence: private::Locator) -> Result<Seq, ArchiveError> {
        self.append_protected(SELECTIVE_FORMAT, evidence).await
    }

    async fn append_protected(&mut self, format: u32, evidence: private::Locator) -> Result<Seq, ArchiveError> {
        // A private locator is a fixed array of bytes; it has no private record metadata.
        let bytes =
            serde_json::to_vec(&PrivateSegment { format, evidence }).expect("an opaque locator always serializes");
        self.append_encoded(bytes.into()).await
    }

    async fn append_encoded(&mut self, bytes: Bytes) -> Result<Seq, ArchiveError> {
        let fail = |e| match e {
            AppendError::Fenced(seq) => ArchiveError::Fenced(seq),
            AppendError::Unknown { seq, .. } | AppendError::Unresolved(seq) => ArchiveError::Unresolved(seq),
        };
        match self.writer.append(bytes.clone()).await {
            Ok(seq) => Ok(seq),
            Err(AppendError::Unknown { .. }) => match self.writer.reconcile(&bytes).await.map_err(fail)? {
                Reconciled::Durable(seq) => Ok(seq),
                Reconciled::Absent => Err(ArchiveError::NotWritten),
            },
            Err(e) => Err(fail(e)),
        }
    }
}

fn decode(seq: Seq, bytes: &[u8]) -> Result<ArchivedBatch, ArchiveError> {
    #[derive(Deserialize)]
    struct Header {
        format: u32,
    }
    let invalid = || ArchiveError::Corrupt {
        seq,
        reason: "invalid archive segment".into(),
    };
    // Never interpolate a JSON decode error: an invalid segment can contain
    // attacker-supplied strings, including private fields in the wrong place.
    match serde_json::from_slice::<Header>(bytes).map_err(|_| invalid())?.format {
        FORMAT => serde_json::from_slice::<Segment>(bytes)
            .map(|segment| ArchivedBatch::Public(segment.events))
            .map_err(|_| invalid()),
        PRIVATE_FORMAT => serde_json::from_slice::<PrivateSegment>(bytes)
            .map(|segment| ArchivedBatch::Private(segment.evidence))
            .map_err(|_| invalid()),
        SELECTIVE_FORMAT => serde_json::from_slice::<PrivateSegment>(bytes)
            .map(|segment| ArchivedBatch::Selective(segment.evidence))
            .map_err(|_| invalid()),
        _ => Err(invalid()),
    }
}
