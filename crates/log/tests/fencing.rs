//! Two writers can never both acknowledge the same position, and what readers
//! see is exactly what was acknowledged. Readers reject gaps and replay only
//! the requested suffix. (Acceptance test: "start a second writer against the
//! same bucket".)

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use futures::TryStreamExt;
use futures::stream::BoxStream;
use motet_log::{AppendError, Log, ReadError};
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore, ObjectStoreExt,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, Result,
};
use proptest::prelude::*;

/// Counts every object metadata entry yielded by `list` or `list_with_offset`.
#[derive(Debug, Default)]
struct CountingStore {
    inner: InMemory,
    listed: Arc<AtomicUsize>,
}

impl CountingStore {
    fn take_listed(&self) -> usize {
        self.listed.swap(0, Ordering::SeqCst)
    }

    fn count_stream(&self, stream: BoxStream<'static, Result<ObjectMeta>>) -> BoxStream<'static, Result<ObjectMeta>> {
        let listed = Arc::clone(&self.listed);
        Box::pin(stream.inspect_ok(move |_| {
            listed.fetch_add(1, Ordering::SeqCst);
        }))
    }
}

impl fmt::Display for CountingStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("counting memory store")
    }
}

#[async_trait::async_trait]
impl ObjectStore for CountingStore {
    async fn put_opts(&self, path: &Path, payload: PutPayload, opts: PutOptions) -> Result<PutResult> {
        self.inner.put_opts(path, payload, opts).await
    }

    async fn put_multipart_opts(&self, path: &Path, opts: PutMultipartOptions) -> Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(path, opts).await
    }

    async fn get_opts(&self, path: &Path, opts: GetOptions) -> Result<GetResult> {
        self.inner.get_opts(path, opts).await
    }

    fn delete_stream(&self, paths: BoxStream<'static, Result<Path>>) -> BoxStream<'static, Result<Path>> {
        self.inner.delete_stream(paths)
    }

    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
        self.count_stream(self.inner.list(prefix))
    }

    fn list_with_offset(&self, prefix: Option<&Path>, offset: &Path) -> BoxStream<'static, Result<ObjectMeta>> {
        self.count_stream(self.inner.list_with_offset(prefix, offset))
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }

    async fn copy_opts(&self, from: &Path, to: &Path, opts: CopyOptions) -> Result<()> {
        self.inner.copy_opts(from, to, opts).await
    }
}

/// Two writers take over the same log, then append in the given interleaving.
async fn race(store: Arc<dyn ObjectStore>, schedule: &[bool]) {
    let log = Log::new(store, "shard-0");
    let mut writers = [
        log.writer().await.expect("writer a"),
        log.writer().await.expect("writer b"),
    ];
    let mut fenced = [false, false];
    let mut acknowledged = Vec::new();
    for (step, &second) in schedule.iter().enumerate() {
        let w = usize::from(second);
        let is_fenced = fenced.get_mut(w).expect("a boolean selects one of the two writers");
        if *is_fenced {
            continue;
        }
        let batch = Bytes::from(format!("writer {w} step {step}"));
        match writers
            .get_mut(w)
            .expect("a boolean selects one of the two writers")
            .append(batch.clone())
            .await
        {
            Ok(seq) => acknowledged.push((seq, batch)),
            Err(AppendError::Fenced(_)) => *is_fenced = true,
            Err(e) => panic!("unexpected {e}"),
        }
    }
    assert_eq!(log.read_from(0).await.expect("read"), acknowledged);
}

async fn append_history(log: &Log, batches: Vec<Vec<u8>>) -> Vec<(u64, Bytes)> {
    let mut writer = log.writer().await.expect("writer");
    let mut acknowledged = Vec::with_capacity(batches.len());
    for batch in batches {
        let batch = Bytes::from(batch);
        let seq = writer.append(batch.clone()).await.expect("append");
        acknowledged.push((seq, batch));
    }
    acknowledged
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn readers_see_exactly_the_acknowledged_appends(schedule in proptest::collection::vec(any::<bool>(), 0..40)) {
        tokio::runtime::Builder::new_current_thread().build().expect("runtime")
            .block_on(race(Arc::new(InMemory::new()), &schedule));
    }

    /// Readers report the first absent position, not a truncated or gap-skipping replay.
    /// Removing the gap check or ignoring the requested cursor violates this property.
    #[test]
    fn readers_report_the_first_hole_after_the_cursor(
        layout in proptest::collection::vec(
            (any::<bool>(), proptest::collection::vec(any::<u8>(), 0..65)),
            2..32,
        ),
        hole in 0_usize..31,
        from in prop_oneof![Just(0_u64), 0_u64..33, any::<u64>(), Just(u64::MAX)],
    ) {
        tokio::runtime::Builder::new_current_thread().build().expect("runtime").block_on(async {
            let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
            let log = Log::new(Arc::clone(&store), "read-layout");
            let (mut occupied, batches): (Vec<_>, Vec<_>) = layout.into_iter().unzip();
            let last = occupied.len() - 1;
            occupied[hole % last] = false;
            occupied[last] = true;
            let acknowledged = append_history(&log, batches).await;
            // `Log` cannot delete a segment, so this test builds the path itself and
            // deliberately couples to the layout in `Log::key`.
            for ((seq, _), present) in acknowledged.iter().zip(&occupied) {
                if !present {
                    store.delete(&Path::from(format!("read-layout/{seq:020}"))).await.expect("delete segment");
                }
            }

            // The retained final append bounds the holes; an absent tail is not a gap.
            let missing = acknowledged.iter().zip(&occupied)
                .find(|((seq, _), present)| *seq >= from && !**present)
                .map(|((seq, _), _)| *seq);
            match (missing, log.read_from(from).await) {
                (Some(expected), Err(ReadError::Gap(actual))) => assert_eq!(actual, expected),
                (None, Ok(actual)) => {
                    let expected: Vec<_> = acknowledged.into_iter().filter(|(seq, _)| *seq >= from).collect();
                    assert_eq!(actual, expected);
                }
                (expected, actual) => panic!("expected first hole {expected:?}, got {actual:?}"),
            }
        });
    }

    /// A resumed replay returns only its acknowledged byte suffix, including empty
    /// segments, and lists only keys at or after the cursor. Falling back to an
    /// unbounded listing from zero, ignoring the cursor, or listing another log's
    /// prefix breaks this property.
    #[test]
    fn resumed_reads_return_only_the_acknowledged_suffix(
        batches in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..65), 0..32),
        from in prop_oneof![Just(0_u64), 0_u64..33, any::<u64>(), Just(u64::MAX)],
    ) {
        tokio::runtime::Builder::new_current_thread().build().expect("runtime").block_on(async {
            let store = Arc::new(CountingStore::default());
            let log = Log::new(Arc::clone(&store) as Arc<dyn ObjectStore>, "read-target");
            // A prefix-colliding neighbor fails a listing that matches by string prefix.
            let neighbor = Log::new(Arc::clone(&store) as Arc<dyn ObjectStore>, "read-target-extra");
            neighbor.writer().await.expect("neighbor writer")
                .append(Bytes::from_static(b"unrelated log")).await.expect("append neighbor");
            let acknowledged = append_history(&log, batches).await;
            let expected: Vec<_> = acknowledged.into_iter().filter(|(seq, _)| *seq >= from).collect();
            let _ = store.take_listed();
            assert_eq!(log.read_from(from).await.expect("read suffix"), expected);
            assert_eq!(store.take_listed(), expected.len());
        });
    }
}

/// Catch-up reads list only segments at or after `from` across every cursor
/// boundary (`0`, `1`, last segment, and past the end). Scanning from zero or
/// passing an inclusive offset that skips `from` breaks this property.
#[tokio::test]
async fn read_from_bounds_listing_across_cursor_boundaries() {
    let store = Arc::new(CountingStore::default());
    let log = Log::new(Arc::clone(&store) as Arc<dyn ObjectStore>, "shard");
    let sibling = Log::new(Arc::clone(&store) as Arc<dyn ObjectStore>, "shard-sibling");
    sibling
        .writer()
        .await
        .expect("sibling writer")
        .append(Bytes::from_static(b"sibling"))
        .await
        .expect("append sibling");

    let batches: Vec<Vec<u8>> = (0..8_u8).map(|i| vec![i; usize::from(i) + 1]).collect();
    let acknowledged = append_history(&log, batches).await;

    for (from, expected_slice) in [
        (0_u64, &acknowledged[0..]),
        (1, &acknowledged[1..]),
        (7, &acknowledged[7..]),
        (8, &acknowledged[8..]),
        (100, &acknowledged[8..]),
        (u64::MAX, &acknowledged[8..]),
    ] {
        let _ = store.take_listed();
        let actual = log.read_from(from).await.expect("contiguous boundary read");
        assert_eq!(actual, expected_slice, "unexpected segments for from={from}");
        assert_eq!(
            store.take_listed(),
            expected_slice.len(),
            "read_from({from}) listed segments before the cursor"
        );
    }
}

/// Bounded reads detect both a missing `from` segment (when higher segments
/// exist) and a later gap without scanning before `from`. Dropping the initial
/// cursor check or falling back to an unbounded scan breaks this property.
#[tokio::test]
async fn read_from_detects_missing_start_and_later_gaps_without_scanning_earlier() {
    let store = Arc::new(CountingStore::default());
    let log = Log::new(Arc::clone(&store) as Arc<dyn ObjectStore>, "gapped");
    let batches: Vec<Vec<u8>> = (0..8_u8).map(|i| vec![i]).collect();
    let acknowledged = append_history(&log, batches).await;

    for hole in [3_u64, 5] {
        store
            .delete(&Path::from(format!("gapped/{hole:020}")))
            .await
            .expect("delete hole");
    }

    // Missing `from` itself when later segments (`4`, `6`, `7`) remain.
    let _ = store.take_listed();
    assert!(matches!(log.read_from(3).await, Err(ReadError::Gap(3))));
    assert_eq!(store.take_listed(), 3);

    // Present `from` (`4`), followed by a gap at `5`.
    let _ = store.take_listed();
    assert!(matches!(log.read_from(4).await, Err(ReadError::Gap(5))));
    assert_eq!(store.take_listed(), 3);

    // Contiguous tail after the last hole (`6`, `7`).
    let _ = store.take_listed();
    assert_eq!(log.read_from(6).await.expect("contiguous tail"), acknowledged[6..]);
    assert_eq!(store.take_listed(), 2);

    // Full read from `0` still reports the earliest gap (`3`).
    let _ = store.take_listed();
    assert!(matches!(log.read_from(0).await, Err(ReadError::Gap(3))));
    assert_eq!(store.take_listed(), 6);
}

/// Bounded reads ignore nested child logs (even under the exclusive offset key)
/// and sibling prefixes. Treating a recursive child object or string-prefix
/// neighbor as a segment leaks records or manufactures gaps.
#[tokio::test]
async fn bounded_reads_ignore_nested_and_sibling_prefixes() {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let parent = Log::new(Arc::clone(&store), "worlds");
    let sibling = Log::new(Arc::clone(&store), "worlds-sibling");
    // Child keys under `000...0001/` sort strictly after offset `worlds/000...0001`.
    let child_at_offset = Log::new(Arc::clone(&store), "worlds/00000000000000000001");
    let child_past_end = Log::new(Arc::clone(&store), "worlds/00000000000000000009");

    let parent_history = append_history(
        &parent,
        vec![b"p0".to_vec(), b"p1".to_vec(), b"p2".to_vec(), b"p3".to_vec()],
    )
    .await;
    let _ = append_history(&sibling, vec![b"s0".to_vec(), b"s1".to_vec()]).await;
    let child_history = append_history(&child_at_offset, vec![b"c0".to_vec(), b"c1".to_vec()]).await;
    let _ = append_history(&child_past_end, vec![b"far".to_vec()]).await;

    for from in 0..=5_u64 {
        let start = usize::try_from(from).expect("small cursor").min(parent_history.len());
        assert_eq!(
            parent.read_from(from).await.expect("parent suffix"),
            parent_history[start..],
            "nested or sibling prefix leaked at from={from}"
        );
    }
    assert_eq!(
        child_at_offset.read_from(1).await.expect("child suffix"),
        child_history[1..],
    );
}

/// A nested log cannot supply positions to its parent. Parsing the last path
/// component of a recursive listing makes replay or takeover see the wrong log.
#[tokio::test]
async fn nested_logs_do_not_supply_each_others_positions() {
    assert_nested_log_isolation(Arc::new(InMemory::new())).await;
}

async fn assert_nested_log_isolation(store: Arc<dyn ObjectStore>) {
    let parent = Log::new(Arc::clone(&store), "worlds");
    // The directory itself looks like a segment name, but the object is below it.
    let child = Log::new(store, "worlds/00000000000000000007");
    let child_batch = Bytes::from_static(b"child history");
    child
        .writer()
        .await
        .expect("child writer")
        .append(child_batch.clone())
        .await
        .expect("append to child");

    let parent_first = Bytes::from_static(b"parent history 0");
    let parent_second = Bytes::from_static(b"parent history 1");
    let mut parent_writer = parent.writer().await.expect("parent writer");
    assert_eq!(
        parent_writer
            .append(parent_first.clone())
            .await
            .expect("append parent 0"),
        0,
    );
    assert_eq!(
        parent_writer
            .append(parent_second.clone())
            .await
            .expect("append parent 1"),
        1,
    );
    assert_eq!(
        parent.read_from(0).await.expect("parent replay from 0"),
        [(0, parent_first), (1, parent_second.clone())]
    );
    assert_eq!(
        parent.read_from(1).await.expect("parent replay from 1"),
        [(1, parent_second)]
    );
    assert_eq!(parent.read_from(2).await.expect("parent replay past end"), []);
    assert_eq!(child.read_from(0).await.expect("child replay"), [(0, child_batch)]);
}

/// A numeric filename is not a segment unless it is a canonical log key.
/// Parsing an alias as a position can manufacture a gap or move the writer's head.
#[tokio::test]
async fn noncanonical_numeric_names_do_not_supply_positions() {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let log = Log::new(Arc::clone(&store), "shard");
    for alias in ["shard/0", "shard/+0000000000000000008"] {
        store
            .put(&Path::from(alias), Bytes::from_static(b"not a segment").into())
            .await
            .expect("write a non-segment object");
    }

    let batch = Bytes::from_static(b"real segment");
    assert_eq!(
        log.writer()
            .await
            .expect("writer")
            .append(batch.clone())
            .await
            .expect("append at the first position"),
        0,
    );
    assert_eq!(log.read_from(0).await.expect("replay"), [(0, batch)]);
}

/// The real store lists nested objects recursively too. A child log must not
/// create gaps in its parent's history on that backend.
#[tokio::test]
#[ignore = "integration: needs S3 (devenv up)"]
async fn fault_nested_logs_against_real_bucket() {
    assert_nested_log_isolation(motet_testkit::services::bucket()).await;
}

/// The same race against the real bucket: this is also what checks that the
/// development and CI object store implements create-only PUTs.
#[tokio::test]
#[ignore = "integration: needs S3 (devenv up)"]
async fn fault_second_writer_against_real_bucket() {
    race(
        motet_testkit::services::bucket(),
        &[false, true, true, false, false, true, false],
    )
    .await;
}
