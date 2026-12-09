//! A shard's current state: one SlateDB database, written only by the
//! shard's writer (see `shard`), read by everyone else through [`Reader`].
//!
//! SlateDB's own write-ahead log is off. The shard's log is the only one
//! (docs/adr/0014-tenor-state-in-slatedb.md): a batch reaches the database
//! only after its log segment is durable, together with the marker saying
//! which segment it was, so the database always holds a whole prefix of the
//! log and replay starts after the marker. The database can lag the log after
//! a crash, never lead it.

pub mod keys;
pub(crate) mod space_uris;

use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::time::Duration;

use atproto_dasl::{BlockStorage, Cid, StorageError};
use bytes::Bytes;
use motet_rules::Did;
use object_store::ObjectStore;
use slatedb::db_cache::moka::{MokaCache, MokaCacheOptions};
use slatedb::{Db, Settings};

use crate::keys::{KeyError, MasterKey, Purpose};

// Cache immutable SST blocks and metadata, not record or policy decisions.
const TABLE_CACHE_BYTES: u64 = 32 * 1024 * 1024;

/// The database a shard keeps its state in: `state/{shard}/` beside the
/// shard's log, through the same object-store client so conditional writes
/// behave the same for both.
pub async fn open(store: Arc<dyn ObjectStore>, shard: &str) -> Result<Db, slatedb::Error> {
    let table_cache = Arc::new(MokaCache::new_with_opts(MokaCacheOptions {
        max_capacity: TABLE_CACHE_BYTES,
        ..MokaCacheOptions::default()
    }));
    Db::builder(format!("state/{shard}"), store)
        .with_settings(settings())
        // This cache belongs to one Db, so no other shard uses its ID.
        .with_db_cache(table_cache, 0)
        .build()
        .await
}

fn settings() -> Settings {
    Settings {
        wal_enabled: false,
        // The shard flushes at its own checkpoints; a timer flush would only
        // add PUTs between them.
        flush_interval: None,
        // How soon a fenced writer notices when it isn't writing: its writes
        // notice at once. vlpds uses the same.
        manifest_poll_interval: Duration::from_secs(10),
        // Each checkpoint's flush adds a small L0 table holding the marker
        // keys. Past SlateDB's defaults of 8 tables (in all, and covering any
        // one key), a flush waits until the writer next reads the manifest and
        // sees the compactor's work, up to `manifest_poll_interval`, and every
        // World on the shard waits with it. vlpds allows 32.
        l0_max_ssts: 32,
        l0_max_ssts_per_key: 32,
        ..Settings::default()
    }
}

/// Why the database couldn't be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Db(#[from] slatedb::Error),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error("the scan exceeded its byte limit")]
    ScanLimit,
}

/// Committed state, for everything outside the shard's writer: sync
/// endpoints, queries, credential minting. It never sees an operation that
/// hasn't been acknowledged.
// Not derived: SlateDB's `Db` has no `Debug`.
#[derive(Clone)]
pub struct Reader {
    db: Arc<Db>,
    master: Arc<MasterKey>,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

impl Reader {
    pub(crate) fn new(db: Arc<Db>, master: Arc<MasterKey>) -> Self {
        Self { db, master }
    }

    pub async fn get(&self, key: &[u8]) -> Result<Option<Bytes>, ReadError> {
        Ok(self.db.get(key).await?)
    }

    /// Up to `limit` entries under `prefix`, in key order, starting after
    /// `after` (a full key) when given.
    pub async fn scan(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Bytes, Bytes)>, ReadError> {
        self.scan_window(prefix, after, limit, None).await
    }

    /// Like `scan`, but counts bytes before retaining each row. At most one
    /// additional row has been read when the scan reaches its byte ceiling.
    pub(crate) async fn scan_window(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        mut remaining_bytes: Option<usize>,
    ) -> Result<Vec<(Bytes, Bytes)>, ReadError> {
        let lower = match after {
            Some(after) if after >= prefix => {
                let Some(suffix) = after.strip_prefix(prefix) else {
                    return Ok(Vec::new());
                };
                Excluded(suffix)
            }
            _ => Unbounded,
        };
        let mut iter = self.db.scan_prefix(prefix, (lower, Unbounded)).await?;
        let mut out = Vec::new();
        while out.len() < limit {
            let Some(kv) = iter.next().await? else { break };
            if let Some(remaining) = &mut remaining_bytes {
                *remaining = remaining
                    .checked_sub(kv.key.len().saturating_add(kv.value.len()))
                    .ok_or(ReadError::ScanLimit)?;
            }
            out.push((kv.key, kv.value));
        }
        Ok(out)
    }

    /// A World's key, unsealed.
    pub async fn key(
        &self,
        world: &Did,
        purpose: Purpose,
    ) -> Result<Option<atproto_identity::key::KeyData>, ReadError> {
        let Some(sealed) = self.get(&keys::sealed_key(world, purpose)).await? else {
            return Ok(None);
        };
        Ok(Some(self.master.unseal(world, purpose, &sealed)?))
    }

    /// A World's committed repo blocks, read-only.
    #[must_use]
    pub fn blocks(&self, world: &Did) -> ReadBlocks {
        ReadBlocks {
            db: Arc::clone(&self.db),
            world: world.clone(),
        }
    }
}

/// A World's committed repo blocks as atproto-dasl block storage, for reading
/// a repo (MST walks, CAR export). Writing through it is refused: blocks are
/// written only by operations on the shard's writer.
#[derive(Clone)]
pub struct ReadBlocks {
    db: Arc<Db>,
    world: Did,
}

impl std::fmt::Debug for ReadBlocks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadBlocks")
            .field("world", &self.world)
            .finish_non_exhaustive()
    }
}

fn storage_error(e: &slatedb::Error) -> StorageError {
    StorageError::Io(std::io::Error::other(e.to_string()))
}

fn read_only() -> StorageError {
    StorageError::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "committed blocks are read-only; write through the shard",
    ))
}

impl BlockStorage for ReadBlocks {
    fn put(&mut self, _cid: &Cid, _data: Vec<u8>) -> impl Future<Output = Result<(), StorageError>> + Send {
        std::future::ready(Err(read_only()))
    }

    async fn get(&self, cid: &Cid) -> Result<Option<Vec<u8>>, StorageError> {
        let key = keys::block(&self.world, &cid.to_bytes());
        let value = self.db.get(&key).await.map_err(|e| storage_error(&e))?;
        Ok(value.map(|v| v.to_vec()))
    }

    async fn contains(&self, cid: &Cid) -> Result<bool, StorageError> {
        Ok(self.get(cid).await?.is_some())
    }

    fn remove(&mut self, _cid: &Cid) -> impl Future<Output = Result<Option<Vec<u8>>, StorageError>> + Send {
        std::future::ready(Err(read_only()))
    }

    fn memory_usage(&self) -> usize {
        0
    }

    fn block_count(&self) -> usize {
        0
    }

    fn cids(&self) -> Box<dyn Iterator<Item = Cid> + '_> {
        // Listing every block needs an async scan; nothing that reads a
        // committed repo walks storage this way (CAR export walks from the
        // commit instead).
        Box::new(std::iter::empty())
    }

    fn clear(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send {
        std::future::ready(Err(read_only()))
    }
}
