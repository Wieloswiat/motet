//! Track the greatest published place, not the last decision or newest
//! record key. Publications can arrive out of order and edits keep a place.

use atproto_space::RecordUri;
use atproto_space::storage::{OplogCursor, OplogPage, SpaceRepoStorage};
use motet_lexicons::Record;
use motet_lexicons::at_motet_pilot_admission::{Admission, Place};
use motet_lexicons::at_motet_pilot_post::Post;
use motet_rules::Did;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::shard::Txn;
use crate::spaces::storage::TxnStorage;
use crate::spaces::{self, SpaceError, SpaceInfo};

// Stop after the scene that spends this budget. A last cold scene may
// require one complete snapshot, bounded like the AppView private reader.
pub(super) const PAGE_BUDGET: usize = 256;
const SNAPSHOT: u32 = 4096;
const DELTA: u32 = 32;

#[derive(Serialize, Deserialize)]
struct Head {
    rev: String,
    latest: Option<(i64, i64)>,
}

impl Head {
    fn place(&self) -> Option<Place> {
        self.latest.map(|(epoch, seq)| Place {
            epoch,
            seq,
            extra: serde_json::Map::new(),
        })
    }

    // The shard keeps every operation and joins only values still at their
    // exact CID. Never treat a partial page as a current result.
    fn advance(&mut self, info: &SpaceInfo, page: OplogPage) -> Result<bool, SpaceError> {
        if page.ops.len() > DELTA as usize || page.ops.last().is_none_or(|op| op.rev != self.rev) {
            return Ok(false);
        }
        for op in page.ops {
            if op.collection.as_deref() != Some(Admission::NSID) {
                continue;
            }
            if op.action != "create" {
                return Ok(false);
            }
            self.include(
                info,
                op.rkey.as_deref().ok_or(SpaceError::Conflict)?,
                op.cid.as_deref().ok_or(SpaceError::Conflict)?,
                op.value.as_deref().ok_or(SpaceError::Conflict)?,
            )?;
        }
        Ok(true)
    }

    fn include(&mut self, info: &SpaceInfo, rkey: &str, cid: &str, value: &[u8]) -> Result<(), SpaceError> {
        if !super::valid_tid(rkey) || atproto_dasl::cid::compute_cid(value).to_string() != cid {
            return Err(SpaceError::Conflict);
        }
        let record: Admission = atproto_dasl::from_slice(value).map_err(|_| SpaceError::Conflict)?;
        let post = RecordUri::parse(&record.post.uri)?;
        if record.extra.get("$type").and_then(Value::as_str) != Some(Admission::NSID)
            || record.scene != info.space.space_key.as_str()
            || post.space != info.space
            || post.collection != Post::NSID
            || post.author_did != record.author
            || post.to_string() != record.post.uri
            || record.place.epoch < 0
            || record.place.seq < 0
        {
            return Err(SpaceError::Conflict);
        }
        self.latest = self.latest.max(Some((record.place.epoch, record.place.seq)));
        Ok(())
    }
}

pub(super) async fn latest(
    txn: &mut Txn<'_>,
    world: &Did,
    info: &SpaceInfo,
    remaining: &mut usize,
) -> Result<Option<Place>, SpaceError> {
    let key = format!("u/{world}/member-latest/{}/{}", info.space.space_key, info.generation).into_bytes();
    let cached = txn
        .get(&key)
        .await?
        .and_then(|bytes| txn.open_application(&key, &bytes).ok())
        .and_then(|plain| serde_json::from_slice::<Head>(&plain).ok());
    let rev = spaces::storage::current_state_txn(txn, world, &info.space)
        .await?
        .rev
        .ok_or(SpaceError::Conflict)?;
    if let Some(head) = cached.as_ref()
        && head.rev == rev
    {
        return Ok(head.place());
    }
    let store = TxnStorage::new(txn, world);
    let mut head = Head { rev, latest: None };
    if let Some(previous) = cached
        && previous.rev < head.rev
    {
        let after = OplogCursor::new(previous.rev, u32::MAX);
        let page = store.read_oplog(&info.space, Some(&after), DELTA + 1).await?;
        *remaining = remaining.saturating_sub(page.ops.len());
        head.latest = previous.latest;
        if head.advance(info, page)? {
            return save(store.finish(), key, &head);
        }
        head.latest = None;
    }
    let page = store
        .list_records(&info.space, Admission::NSID, None, SNAPSHOT, true)
        .await?;
    if page.cursor.is_some() {
        return Err(SpaceError::Conflict);
    }
    *remaining = remaining.saturating_sub(page.records.len());
    for row in page.records {
        if row.collection != Admission::NSID {
            return Err(SpaceError::Conflict);
        }
        head.include(info, &row.rkey, &row.cid, &row.value)?;
    }
    save(store.finish(), key, &head)
}

fn save(txn: &mut Txn<'_>, key: Vec<u8>, head: &Head) -> Result<Option<Place>, SpaceError> {
    let sealed = txn.seal_application(&key, &serde_json::to_vec(head)?)?;
    txn.put(key, sealed.into());
    Ok(head.place())
}
