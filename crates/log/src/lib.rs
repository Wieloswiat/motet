//! An append-only log in an object-storage bucket.
//!
//! Both of Motet's services keep what must last this way, after vlpds: the
//! bucket is the only durable store and every node is replaceable.
//!
//! - A tenor group-commits each shard's World commands into its log and
//!   acknowledges a command only once the segment holding it is durable.
//!   SlateDB will hold current state and replay checkpoints on top (see
//!   `docs/adr/0006-storage.md`); the log stays the only write-ahead log.
//! - The AppView appends every verified record to its archive before
//!   PostgreSQL applies it, so projections rebuild from the bucket without
//!   re-crawling the network.
//!
//! **Fencing is the key space.** Segment `n` is written with a create-only
//! PUT. Two processes that both think they own a shard race for the same key;
//! exactly one succeeds and the other learns it was fenced, so no two writers
//! can ever acknowledge different contents for the same position. There is no
//! lease to expire and no clock involved.
//!
//! **Ambiguity is explicit.** A PUT that fails with anything but "already
//! exists" may or may not have happened. [`Writer::append`] returns
//! [`AppendError::Unknown`], and the only way forward is
//! [`Writer::reconcile`], which reads the key back. A write is never retried
//! blindly.

use std::sync::Arc;

use bytes::Bytes;
use futures::TryStreamExt;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload};
use thiserror::Error;

/// A position in the log. Segments are numbered from zero without gaps.
pub type Seq = u64;

// A u64 has at most 20 decimal digits.
const SEGMENT_DIGITS: usize = 20;

#[derive(Debug, Error)]
pub enum AppendError {
    /// Another writer holds this position. This writer must stop: it no longer
    /// owns the log.
    #[error("fenced: segment {0} was written by another writer")]
    Fenced(Seq),
    /// The write may or may not be durable. Call [`Writer::reconcile`].
    #[error("segment {seq} may or may not have been written: {source}")]
    Unknown {
        seq: Seq,
        #[source]
        source: object_store::Error,
    },
    /// The writer is waiting on a reconciliation and accepts nothing else.
    #[error("segment {0} is unresolved; reconcile before appending")]
    Unresolved(Seq),
}

#[derive(Debug, Error)]
pub enum ReadError {
    #[error(transparent)]
    Store(#[from] object_store::Error),
    #[error("segment {0} is missing: the log has a gap")]
    Gap(Seq),
}

/// A log under one prefix of a bucket.
/// Only immediate children with canonical segment names belong to this log.
#[derive(Clone, Debug)]
pub struct Log {
    store: Arc<dyn ObjectStore>,
    prefix: Path,
}

impl Log {
    pub fn new(store: Arc<dyn ObjectStore>, prefix: impl Into<Path>) -> Self {
        Self {
            store,
            prefix: prefix.into(),
        }
    }

    fn key(&self, seq: Seq) -> Path {
        // Zero-padded so lexicographic listing is numeric order.
        self.prefix.clone().join(format!("{seq:0SEGMENT_DIGITS$}"))
    }

    /// Positions at or after `from` present in the bucket, in order.
    async fn positions_from(&self, from: Seq) -> Result<Vec<Seq>, ReadError> {
        // Equal-width decimal names keep lexicographic order equal to numeric order.
        // Because `list_with_offset` is exclusive, start at `from - 1` to include `from`.
        let listing = from.checked_sub(1).map_or_else(
            || self.store.list(Some(&self.prefix)),
            |before| self.store.list_with_offset(Some(&self.prefix), &self.key(before)),
        );
        let mut seqs: Vec<Seq> = listing
            .map_ok(|meta| {
                // Object-store listings include subdirectories, which can hold other logs.
                let mut parts = meta.location.prefix_match(&self.prefix)?;
                let name = parts.next()?;
                let name = name.as_ref();
                if parts.next().is_some() || name.len() != SEGMENT_DIGITS || !name.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                name.parse::<Seq>().ok()
            })
            .try_collect::<Vec<_>>()
            .await?
            .into_iter()
            .flatten()
            .collect();
        seqs.sort_unstable();
        Ok(seqs)
    }

    /// Takes over the log: the writer appends after the last durable segment.
    /// Taking over never fences anyone by itself; an older writer is fenced the
    /// moment both try the same position.
    pub async fn writer(&self) -> Result<Writer, ReadError> {
        let next = self.positions_from(0).await?.last().map_or(0, |s| s + 1);
        Ok(Writer {
            log: self.clone(),
            next,
            unresolved: None,
        })
    }

    /// Every segment from `from` on, in order. A missing segment in the middle
    /// is an error, never silently skipped. The listing starts at `from`, so
    /// a catch-up read costs the suffix, not the whole history.
    pub async fn read_from(&self, from: Seq) -> Result<Vec<(Seq, Bytes)>, ReadError> {
        let mut out = Vec::new();
        let mut expected = from;
        for seq in self.positions_from(from).await? {
            if seq != expected {
                return Err(ReadError::Gap(expected));
            }
            let bytes = self.store.get(&self.key(seq)).await?.bytes().await?;
            out.push((seq, bytes));
            // Nothing can follow the last representable position, so stop instead of
            // wrapping the cursor back to zero.
            expected = match expected.checked_add(1) {
                Some(next) => next,
                None => break,
            };
        }
        Ok(out)
    }
}

/// The single writer of a log, until another writer fences it.
#[derive(Debug)]
pub struct Writer {
    log: Log,
    next: Seq,
    unresolved: Option<Seq>,
}

/// The outcome of reconciling an ambiguous append.
#[derive(Debug, PartialEq, Eq)]
pub enum Reconciled {
    /// It was written: acknowledge it.
    Durable(Seq),
    /// It was not written: the batch may be appended again.
    Absent,
}

impl Writer {
    /// The position the next append will take.
    #[must_use]
    pub fn next(&self) -> Seq {
        self.next
    }

    /// Makes `batch` durable as the next segment. Only an `Ok` may be
    /// acknowledged to anyone.
    pub async fn append(&mut self, batch: Bytes) -> Result<Seq, AppendError> {
        if let Some(seq) = self.unresolved {
            return Err(AppendError::Unresolved(seq));
        }
        let seq = self.next;
        let options = PutOptions {
            mode: PutMode::Create,
            ..PutOptions::default()
        };
        match self
            .log
            .store
            .put_opts(&self.log.key(seq), PutPayload::from(batch), options)
            .await
        {
            Ok(_) => {
                self.next += 1;
                Ok(seq)
            }
            Err(object_store::Error::AlreadyExists { .. }) => Err(AppendError::Fenced(seq)),
            Err(source) => {
                self.unresolved = Some(seq);
                Err(AppendError::Unknown { seq, source })
            }
        }
    }

    /// Resolves an [`AppendError::Unknown`] by reading the position back.
    /// Different contents there mean another writer took it: fenced.
    pub async fn reconcile(&mut self, batch: &Bytes) -> Result<Reconciled, AppendError> {
        let Some(seq) = self.unresolved else {
            return Ok(Reconciled::Absent);
        };
        match self.log.store.get(&self.log.key(seq)).await {
            Ok(found) => {
                let found = found
                    .bytes()
                    .await
                    .map_err(|source| AppendError::Unknown { seq, source })?;
                if found == *batch {
                    self.unresolved = None;
                    self.next = seq + 1;
                    Ok(Reconciled::Durable(seq))
                } else {
                    Err(AppendError::Fenced(seq))
                }
            }
            Err(object_store::Error::NotFound { .. }) => {
                self.unresolved = None;
                Ok(Reconciled::Absent)
            }
            Err(source) => Err(AppendError::Unknown { seq, source }),
        }
    }
}
