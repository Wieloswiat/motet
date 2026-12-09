use atproto_space::sync::SerializedRecord;
use motet_lexicons::{
    Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_post::Post, group_opensocial_access::Access,
};
use serde_json::json;

use super::*;
use crate::archive::{Archive, ArchiveError};
use crate::event::Event;
use crate::indexer::{IndexError, Indexer, PrivateIngestScope};
use crate::private_spaces::snapshot::verified_fixture;
use crate::projection::{self, ProjectionError};

mod selective;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const AUTHOR: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const SCENE: &str = "3k5c5oqqa2222";
const RECORD: &str = "3k5c5oqqa2225";
const REV: &str = "3k5c5oqqa2226";
const SECRET: &str = "a private author paragraph that must not leave the envelope";

fn audience(scene: &str, generation: u64) -> SpaceGeneration {
    SpaceGeneration {
        space: SpaceId {
            authority: WORLD.into(),
            kind: motet_lexicons::at_motet_pilot_space_membersscene::NSID.into(),
            key: scene.into(),
        },
        generation,
    }
}

fn body() -> SerializedRecord {
    post(RECORD)
}

fn post(key: &str) -> SerializedRecord {
    post_with_body(key, SECRET)
}

fn post_with_body(key: &str, body: &str) -> SerializedRecord {
    SerializedRecord::encode(
        Post::NSID,
        key,
        &json!({
            "$type": Post::NSID, "world": WORLD, "scene": SCENE, "body": body,
            "register": "out-of-character", "createdAt": "2026-12-08T00:00:00Z"
        }),
    )
    .expect("canonical private post")
}

fn archive(store: Arc<dyn ObjectStore>) -> PrivateStore {
    PrivateStore::new(store, [4; 32], Zeroizing::new([2; 32]))
}

async fn listed(store: &dyn ObjectStore) -> Vec<Path> {
    store
        .list(None)
        .map_ok(|meta| meta.location)
        .try_collect()
        .await
        .expect("list fixture store")
}

fn assert_no_plaintext(bytes: &[u8]) {
    for value in [WORLD, AUTHOR, SCENE, RECORD, SECRET] {
        assert!(
            !bytes.windows(value.len()).any(|part| part == value.as_bytes()),
            "protected archive leaked plaintext"
        );
    }
}

/// Valid ciphertext must not open under another Space, generation, position or
/// locator. Failure before staging changes neither the public nor private prefix.
#[tokio::test]
#[ignore = "integration: uses isolated S3"]
async fn protected_envelope_rejects_transplanted_ciphertext_without_prefix_leaks() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let protected = archive(Arc::clone(&private));
    let current = audience(SCENE, 12);
    let old = audience(SCENE, 11);
    let scope = RepoScope::for_job(&current, AUTHOR);
    let stale = verified_fixture(&old, AUTHOR, REV, vec![body()]).await;
    assert!(matches!(
        protected.stage(0, &scope, &stale).await,
        Err(PrivateArchiveError::Scope)
    ));
    assert_eq!(listed(private.as_ref()).await, []);
    assert_eq!(listed(ordinary.as_ref()).await, []);

    let snapshot = verified_fixture(&current, AUTHOR, REV, vec![body()]).await;
    let staged = protected
        .stage(0, &scope, &snapshot)
        .await
        .expect("stage verified bytes");
    let locator = staged.locator();
    let (observed, evidence) = protected
        .read_evidence(0, locator)
        .await
        .expect("recover scoped evidence");
    assert_eq!(observed, scope);
    let record = evidence.versions.first().expect("evidence has post pin");
    assert_eq!(
        protected
            .read_payload(&scope, &record.pin, record.payload)
            .await
            .expect("recover exact body")
            .as_slice(),
        body().bytes
    );
    for wrong in [
        RepoScope::for_job(&old, AUTHOR),
        RepoScope::for_job(&audience("3k5c5oqqa2223", 12), AUTHOR),
    ] {
        assert!(matches!(
            protected.read_payload(&wrong, &record.pin, record.payload).await,
            Err(PrivateArchiveError::Envelope)
        ));
    }
    assert!(matches!(
        protected.read_evidence(1, locator).await,
        Err(PrivateArchiveError::Envelope)
    ));

    let stored = listed(private.as_ref()).await;
    assert_eq!(stored.len(), 3); // evidence, record bytes and erasable wrap
    for path in stored {
        assert_no_plaintext(path.as_ref().as_bytes());
        let bytes = private
            .get(&path)
            .await
            .expect("private object")
            .bytes()
            .await
            .expect("read ciphertext");
        assert_no_plaintext(&bytes);
    }
    let envelope = private
        .get(&locator.path("evidence"))
        .await
        .expect("written evidence")
        .bytes()
        .await
        .expect("ciphertext");
    let transplanted = Locator::random().expect("independent locator");
    private
        .put(&transplanted.path("evidence"), envelope.into())
        .await
        .expect("simulated hostile copying");
    assert!(matches!(
        protected.read_evidence(0, transplanted).await,
        Err(PrivateArchiveError::Envelope)
    ));
    private
        .delete(&transplanted.path("evidence"))
        .await
        .expect("remove tampered test object");
    protected.abandon(staged).await;
    assert_eq!(listed(private.as_ref()).await, []);
    assert_eq!(listed(ordinary.as_ref()).await, []);
}

/// Drop a real PUT's reply, with the option to make the subsequent GET
/// unavailable as well. The backing store remains readable by a new indexer.
#[derive(Debug)]
struct LostPutReply {
    backing: Arc<dyn ObjectStore>,
    prefix: &'static str,
    reconcile_unavailable: bool,
    audit: Option<Arc<std::sync::Mutex<Vec<Path>>>>,
}

impl fmt::Display for LostPutReply {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("archive fixture with a dropped PUT response")
    }
}

#[async_trait::async_trait]
impl ObjectStore for LostPutReply {
    async fn put_opts(
        &self,
        path: &Path,
        body: object_store::PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<object_store::PutResult> {
        let written = self.backing.put_opts(path, body, opts).await?;
        if let Some(audit) = &self.audit {
            audit.lock().expect("fixture audit").push(path.clone());
        }
        if path.as_ref().starts_with(self.prefix) {
            return Err(object_store::Error::Generic {
                store: "fixture",
                source: std::io::Error::other(SECRET).into(),
            });
        }
        Ok(written)
    }

    async fn get_opts(
        &self,
        path: &Path,
        opts: object_store::GetOptions,
    ) -> object_store::Result<object_store::GetResult> {
        if self.reconcile_unavailable && path.as_ref().starts_with(self.prefix) {
            return Err(object_store::Error::Generic {
                store: "fixture",
                source: std::io::Error::other("reconciliation unavailable").into(),
            });
        }
        self.backing.get_opts(path, opts).await
    }

    async fn put_multipart_opts(
        &self,
        path: &Path,
        opts: object_store::PutMultipartOptions,
    ) -> object_store::Result<Box<dyn object_store::MultipartUpload>> {
        self.backing.put_multipart_opts(path, opts).await
    }

    fn delete_stream(
        &self,
        paths: futures::stream::BoxStream<'static, object_store::Result<Path>>,
    ) -> futures::stream::BoxStream<'static, object_store::Result<Path>> {
        self.backing.delete_stream(paths)
    }

    fn list(
        &self,
        prefix: Option<&Path>,
    ) -> futures::stream::BoxStream<'static, object_store::Result<object_store::ObjectMeta>> {
        self.backing.list(prefix)
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<object_store::ListResult> {
        self.backing.list_with_delimiter(prefix).await
    }

    async fn copy_opts(&self, from: &Path, to: &Path, opts: object_store::CopyOptions) -> object_store::Result<()> {
        self.backing.copy_opts(from, to, opts).await
    }
}

/// The private stage can hand no locator to the canonical writer on failure,
/// even when an ambiguous reply followed creation of all its encrypted objects.
#[tokio::test]
#[ignore = "integration: uses isolated S3"]
async fn failed_private_stage_cleans_its_real_writes_and_redacts_store_errors() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let protected = archive(Arc::new(LostPutReply {
        backing: Arc::clone(&private),
        prefix: "evidence/",
        reconcile_unavailable: false,
        audit: None,
    }));
    let target = audience(SCENE, 12);
    let scope = RepoScope::for_job(&target, AUTHOR);
    let verified = verified_fixture(&target, AUTHOR, REV, vec![body()]).await;
    let error = protected
        .stage(0, &scope, &verified)
        .await
        .expect_err("dropped reply is not a successful stage");
    assert!(matches!(error, PrivateArchiveError::Write));
    assert_no_plaintext(error.to_string().as_bytes());
    assert_eq!(listed(private.as_ref()).await, []);
    assert_eq!(listed(ordinary.as_ref()).await, []);
}

/// Identical bytes in another Space never share the original payload or key.
/// Substituting both objects must still fail even though the CID is identical.
#[tokio::test]
#[ignore = "integration: uses isolated S3"]
async fn equal_cids_in_two_verified_spaces_have_independent_payloads() {
    let private = motet_testkit::services::bucket();
    let protected = archive(Arc::clone(&private));
    let left = audience(SCENE, 12);
    let right = audience("3k5c5oqqa2223", 13);
    let access = SerializedRecord::encode(
        Access::NSID,
        "self",
        &json!({
            "$type": Access::NSID, "public": false, "grants": []
        }),
    )
    .expect("encode equal private access bytes");
    let left_proof = verified_fixture(&left, WORLD, REV, vec![access.clone()]).await;
    let right_proof = verified_fixture(&right, WORLD, REV, vec![access]).await;
    let left_scope = RepoScope::for_job(&left, WORLD);
    let right_scope = RepoScope::for_job(&right, WORLD);
    let left_stage = protected.stage(0, &left_scope, &left_proof).await.expect("left stage");
    let right_stage = protected
        .stage(1, &right_scope, &right_proof)
        .await
        .expect("right stage");
    let (_, left_evidence) = protected
        .read_evidence(0, left_stage.locator())
        .await
        .expect("left evidence");
    let (_, right_evidence) = protected
        .read_evidence(1, right_stage.locator())
        .await
        .expect("right evidence");
    let left_version = left_evidence.versions.first().expect("left pin");
    let right_version = right_evidence.versions.first().expect("right pin");
    assert_eq!(left_version.pin.cid, right_version.pin.cid);
    assert_ne!(left_version.payload, right_version.payload);
    for prefix in ["keys", "payload"] {
        let copy = private
            .get(&right_version.payload.path(prefix))
            .await
            .expect("right object")
            .bytes()
            .await
            .expect("ciphertext");
        private
            .put(&left_version.payload.path(prefix), copy.into())
            .await
            .expect("simulate ciphertext substitution");
    }
    assert!(matches!(
        protected
            .read_payload(&left_scope, &left_version.pin, left_version.payload)
            .await,
        Err(PrivateArchiveError::Envelope)
    ));
    protected.abandon(left_stage).await;
    assert!(
        protected
            .read_payload(&right_scope, &right_version.pin, right_version.payload)
            .await
            .is_ok()
    );
    protected.abandon(right_stage).await;
    assert_eq!(listed(private.as_ref()).await, []);
}

/// Evidence remains available if a referenced payload key is unavailable.
/// Missing storage is not treated as either verified content or an erasure.
#[tokio::test]
#[ignore = "integration: uses isolated S3"]
async fn admission_evidence_survives_an_unavailable_record_key() {
    let private = motet_testkit::services::bucket();
    let protected = archive(Arc::clone(&private));
    let target = audience(SCENE, 12);
    let scope = RepoScope::for_job(&target, WORLD);
    let uri = format!("{}/{AUTHOR}/{}/{RECORD}", target.space.space_ref(), Post::NSID);
    let admitted = json!({"uri": uri, "cid": body().cid.to_string()});
    let decision = SerializedRecord::encode(
        Admission::NSID,
        RECORD,
        &json!({
            "$type": Admission::NSID, "post": admitted, "author": AUTHOR,
            "scene": SCENE, "place": {"epoch": 0, "seq": 1}, "authorityRev": 2,
            "createdAt": "2026-12-08T00:00:00Z"
        }),
    )
    .expect("encode World admission");
    let verified = verified_fixture(&target, WORLD, REV, vec![decision]).await;
    let staged = protected
        .stage(0, &scope, &verified)
        .await
        .expect("stage World evidence");
    let (_, evidence) = protected
        .read_evidence(0, staged.locator())
        .await
        .expect("read evidence");
    let pin = evidence.versions.first().expect("World admission pin");
    private
        .delete(&pin.payload.path("keys"))
        .await
        .expect("simulate missing key");
    assert!(matches!(
        protected.read_payload(&scope, &pin.pin, pin.payload).await,
        Err(PrivateArchiveError::Missing)
    ));
    let (_, evidence) = protected
        .read_evidence(0, staged.locator())
        .await
        .expect("evidence is independent");
    let persisted = serde_json::to_value(&evidence).expect("encode normalized facts");
    assert_eq!(persisted.pointer("/versions/0/decision/post"), Some(&admitted));
    protected.abandon(staged).await;
    assert_eq!(listed(private.as_ref()).await, []);
}

async fn private_locator(archive: &Archive, seq: Seq) -> Locator {
    match archive.batches_from(seq).await.expect("mixed archive").first() {
        Some((actual, crate::archive::ArchivedBatch::Private(locator))) if *actual == seq => *locator,
        _ => panic!("missing private reference"),
    }
}

async fn ingest_author(
    indexer: &mut Indexer,
    current: &mut SpaceGeneration,
    snapshot: &VerifiedSceneRepo,
) -> Result<Seq, IndexError> {
    indexer
        .ingest_v2_fixture(PrivateIngestScope::new(current, AUTHOR), snapshot)
        .await
}

/// A retry is a true no-op; a later snapshot stores only new objects and
/// replay needs the protected evidence but not the erasable record keys.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn mixed_replay_reuses_scoped_versions_and_does_not_restore_erased_keys() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let store = Arc::new(archive(Arc::clone(&private)));
    let public = Archive::new(Arc::clone(&ordinary), "archive");
    let all = public.clone().with_private_store(Arc::clone(&store));
    let pool = motet_testkit::services::database().await;
    let mut indexer = Indexer::start(pool.clone(), &all).await.expect("empty archive");
    let identity = |handle: &str| Event::Identity {
        did: WORLD.into(),
        handle: Some(handle.into()),
    };
    assert_eq!(indexer.ingest(&[identity("before.example")]).await.expect("V1"), 0);
    let mut current = audience(SCENE, 12);
    let first = verified_fixture(&current, AUTHOR, REV, vec![body()]).await;
    let first_seq = ingest_author(&mut indexer, &mut current, &first).await.expect("V2");
    assert_eq!(first_seq, 1);
    let first_objects = listed(private.as_ref()).await;
    assert_eq!(first_objects.len(), 3);
    assert_eq!(
        ingest_author(&mut indexer, &mut current, &first)
            .await
            .expect("exact retry"),
        first_seq
    );
    assert_eq!(listed(private.as_ref()).await, first_objects);
    assert_eq!(listed(ordinary.as_ref()).await.len(), 2);
    assert_eq!(indexer.ingest(&[identity("after.example")]).await.expect("V1 again"), 2);

    let first_locator = private_locator(&all, 1).await;
    let (scope, first_evidence) = store.read_evidence(1, first_locator).await.expect("first evidence");
    let first_record = first_evidence.versions.first().expect("first version");
    let key = first_record.payload.path("keys");
    private.delete(&key).await.expect("make retained version unreadable");
    let second_key = "3k5c5oqqa2227";
    let next = verified_fixture(&current, AUTHOR, "3k5c5oqqa2232", vec![body(), post(second_key)]).await;
    assert_eq!(
        ingest_author(&mut indexer, &mut current, &next)
            .await
            .expect("unchanged key need not be fetched"),
        3
    );
    let delta_locator = private_locator(&all, 3).await;
    let (_, delta) = store.read_evidence(3, delta_locator).await.expect("delta evidence");
    assert_eq!(delta.versions.len(), 1);
    assert!(
        delta
            .versions
            .first()
            .is_some_and(|version| version.pin.address.rkey == second_key)
    );
    let objects = listed(private.as_ref()).await;
    assert_eq!(objects.len(), 5);
    assert!(!objects.contains(&key));
    assert!(matches!(
        store
            .read_payload(&scope, &first_record.pin, first_record.payload)
            .await,
        Err(PrivateArchiveError::Missing)
    ));

    let removal = verified_fixture(&current, AUTHOR, "3k5c5oqqa2233", vec![post(second_key)]).await;
    assert_eq!(
        ingest_author(&mut indexer, &mut current, &removal)
            .await
            .expect("removal"),
        4
    );
    assert_unavailable_version_refuses(&mut indexer, &mut current, private.as_ref(), second_key).await;
    assert_eq!(listed(ordinary.as_ref()).await.len(), 5);
    drop(indexer);

    for path in listed(ordinary.as_ref()).await {
        let bytes = ordinary
            .get(&path)
            .await
            .expect("public archive segment")
            .bytes()
            .await
            .expect("segment bytes");
        if serde_json::from_slice::<serde_json::Value>(&bytes).expect("segment JSON")["format"] == 2 {
            assert_no_plaintext(&bytes);
        }
    }
    assert_protected_rebuild(&pool, &public, &all, &private, first_locator).await;
    let current_key: String = sqlx::query_scalar("SELECT rkey FROM projection.private_current")
        .fetch_one(&pool)
        .await
        .expect("remaining key");
    assert_eq!(current_key, second_key);
    let historical: i64 = sqlx::query_scalar("SELECT count(*) FROM projection.private_versions")
        .fetch_one(&pool)
        .await
        .expect("historical pins");
    assert_eq!(historical, 2);
    let handle: String = sqlx::query_scalar("SELECT handle FROM projection.accounts")
        .fetch_one(&pool)
        .await
        .expect("latest V1 state");
    assert_eq!(handle, "after.example");
}

async fn assert_unavailable_version_refuses(
    indexer: &mut Indexer,
    current: &mut SpaceGeneration,
    private: &dyn ObjectStore,
    second_key: &str,
) {
    let returned = verified_fixture(current, AUTHOR, "3k5c5oqqa2234", vec![body(), post(second_key)]).await;
    let before_refusal = listed(private).await;
    assert!(matches!(
        ingest_author(indexer, current, &returned).await,
        Err(IndexError::PrivateArchive(PrivateArchiveError::HistoricalVersion))
    ));
    assert_eq!(listed(private).await, before_refusal);
    let mut recreated = audience(SCENE, 13);
    assert!(matches!(
        ingest_author(indexer, &mut recreated, &returned).await,
        Err(IndexError::PrivateArchive(PrivateArchiveError::Scope))
    ));
}

async fn assert_protected_rebuild(
    pool: &sqlx::PgPool,
    public: &Archive,
    all: &Archive,
    private: &Arc<dyn ObjectStore>,
    first_locator: Locator,
) {
    let watermark = || sqlx::query_scalar::<_, i64>("SELECT archive_seq FROM projection.meta");
    assert!(matches!(
        Indexer::start(pool.clone(), public).await,
        Err(IndexError::Projection(ProjectionError::Archive(
            ArchiveError::PrivateUnavailable(4)
        )))
    ));
    assert!(matches!(
        projection::rebuild(pool, public).await,
        Err(ProjectionError::Archive(ArchiveError::PrivateUnavailable(1)))
    ));
    assert_eq!(watermark().fetch_one(pool).await.expect("old view intact"), 4);
    let wrong_key = public.clone().with_private_store(Arc::new(PrivateStore::new(
        Arc::clone(private),
        [4; 32],
        Zeroizing::new([9; 32]),
    )));
    assert!(matches!(
        Indexer::start(pool.clone(), &wrong_key).await,
        Err(IndexError::Projection(ProjectionError::PrivateArchive(
            PrivateArchiveError::Envelope
        )))
    ));
    assert!(matches!(
        projection::rebuild(pool, &wrong_key).await,
        Err(ProjectionError::PrivateArchive(PrivateArchiveError::Envelope))
    ));
    assert_eq!(watermark().fetch_one(pool).await.expect("old view still intact"), 4);
    let evidence_path = first_locator.path("evidence");
    let evidence_bytes = private
        .get(&evidence_path)
        .await
        .expect("evidence")
        .bytes()
        .await
        .expect("ciphertext");
    private.delete(&evidence_path).await.expect("simulate missing evidence");
    assert!(matches!(
        projection::rebuild(pool, all).await,
        Err(ProjectionError::PrivateArchive(PrivateArchiveError::Missing))
    ));
    assert_eq!(
        watermark()
            .fetch_one(pool)
            .await
            .expect("old view intact without evidence"),
        4
    );
    private
        .put(&evidence_path, evidence_bytes.into())
        .await
        .expect("restore exact test evidence");
    projection::rebuild(pool, all)
        .await
        .expect("rebuild needs only evidence and its key");
    assert_eq!(watermark().fetch_one(pool).await.expect("rebuilt watermark"), 4);
}

/// Even an authentic incoming snapshot cannot make a damaged local index the
/// predecessor of a new durable delta. The existing archive repairs it.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn damaged_private_index_cannot_supply_a_new_predecessor() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let all =
        Archive::new(Arc::clone(&ordinary), "archive").with_private_store(Arc::new(archive(Arc::clone(&private))));
    let pool = motet_testkit::services::database().await;
    let mut indexer = Indexer::start(pool.clone(), &all).await.expect("empty archive");
    let mut current = audience(SCENE, 12);
    let first = verified_fixture(&current, AUTHOR, REV, vec![body()]).await;
    indexer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &first)
        .await
        .expect("first snapshot");
    let removal = verified_fixture(&current, AUTHOR, "3k5c5oqqa2232", vec![]).await;
    sqlx::query("DELETE FROM projection.private_current")
        .execute(&pool)
        .await
        .expect("damage derived index only");
    assert!(matches!(
        indexer
            .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &removal)
            .await,
        Err(IndexError::Projection(ProjectionError::PrivateState))
    ));
    assert_eq!(listed(private.as_ref()).await.len(), 3);
    assert_eq!(listed(ordinary.as_ref()).await.len(), 1);
    drop(indexer);
    projection::rebuild(&pool, &all)
        .await
        .expect("restore the authenticated predecessor");
    let mut indexer = Indexer::start(pool, &all).await.expect("restart from repaired index");
    assert_eq!(
        indexer
            .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &removal)
            .await
            .expect("next snapshot"),
        1
    );
}

/// A proven competing canonical append can discard its own staged objects,
/// but an unobservable append must retain dependencies and poison its writer.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn conflicting_and_uncertain_private_appends_preserve_reachable_objects() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let store = Arc::new(archive(Arc::clone(&private)));
    let healthy = Archive::new(Arc::clone(&ordinary), "archive").with_private_store(Arc::clone(&store));
    let pool = motet_testkit::services::database().await;
    let mut first_writer = Indexer::start(pool.clone(), &healthy).await.expect("first writer");
    let mut rival = Indexer::start(pool.clone(), &healthy)
        .await
        .expect("same next position");
    let mut scope = audience(SCENE, 12);
    let first = verified_fixture(&scope, AUTHOR, REV, vec![body()]).await;
    first_writer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut scope, AUTHOR), &first)
        .await
        .expect("first canonical locator");
    let before_rival = listed(private.as_ref()).await;
    let next = verified_fixture(&scope, AUTHOR, "3k5c5oqqa2232", vec![body(), post("3k5c5oqqa2227")]).await;
    assert!(matches!(
        rival
            .ingest_v2_fixture(PrivateIngestScope::new(&mut scope, AUTHOR), &next)
            .await,
        Err(IndexError::Archive(ArchiveError::Fenced(0)))
    ));
    assert_eq!(listed(private.as_ref()).await, before_rival);
    drop(first_writer);
    drop(rival);

    let fault = |reconcile_unavailable| {
        Archive::new(
            Arc::new(LostPutReply {
                backing: Arc::clone(&ordinary),
                prefix: "archive/",
                reconcile_unavailable,
                audit: None,
            }),
            "archive",
        )
        .with_private_store(Arc::clone(&store))
    };
    let mut reconciled = Indexer::start(pool.clone(), &fault(false))
        .await
        .expect("already caught up");
    assert_eq!(
        reconciled
            .ingest_v2_fixture(PrivateIngestScope::new(&mut scope, AUTHOR), &next)
            .await
            .expect("exact bytes reconciled"),
        1
    );
    assert_eq!(listed(private.as_ref()).await.len(), 6);
    drop(reconciled);

    let newest = verified_fixture(&scope, AUTHOR, "3k5c5oqqa2233", vec![body()]).await;
    let mut uncertain = Indexer::start(pool.clone(), &fault(true))
        .await
        .expect("already caught up");
    assert!(matches!(
        uncertain
            .ingest_v2_fixture(PrivateIngestScope::new(&mut scope, AUTHOR), &newest)
            .await,
        Err(IndexError::Archive(ArchiveError::Unresolved(2)))
    ));
    assert!(matches!(uncertain.ingest(&[]).await, Err(IndexError::Poisoned)));
    let before_recovery = listed(private.as_ref()).await;
    assert_eq!(before_recovery.len(), 7);
    let checkpoint = || sqlx::query_scalar::<_, i64>("SELECT archive_seq FROM projection.meta");
    assert_eq!(checkpoint().fetch_one(&pool).await.expect("no premature apply"), 1);
    drop(uncertain);

    let mut restarted = Indexer::start(pool.clone(), &healthy)
        .await
        .expect("canonical locator still readable");
    assert_eq!(
        checkpoint()
            .fetch_one(&pool)
            .await
            .expect("restart applies position two"),
        2
    );
    assert_eq!(
        restarted
            .ingest_v2_fixture(PrivateIngestScope::new(&mut scope, AUTHOR), &newest)
            .await
            .expect("same receipt after restart"),
        2
    );
    assert_eq!(listed(private.as_ref()).await, before_recovery);
    assert_eq!(listed(ordinary.as_ref()).await.len(), 3);
}

/// The same author address can return with the same CID and stored body,
/// but cannot thereby erase the evidence that it once disappeared.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn observed_removal_survives_same_cid_reappearance_and_rebuild() {
    let private = motet_testkit::services::bucket();
    let store = Arc::new(archive(Arc::clone(&private)));
    let all = Archive::new(motet_testkit::services::bucket(), "archive").with_private_store(store);
    let pool = motet_testkit::services::database().await;
    let mut indexer = Indexer::start(pool.clone(), &all).await.expect("indexer");
    let mut current = audience(SCENE, 12);
    let present = verified_fixture(&current, AUTHOR, REV, vec![body()]).await;
    let absent = verified_fixture(&current, AUTHOR, "3k5c5oqqa2232", vec![]).await;
    let returned = verified_fixture(&current, AUTHOR, "3k5c5oqqa2233", vec![body()]).await;
    let version = || sqlx::query_as::<_, (String, Vec<u8>)>("SELECT cid, payload FROM projection.private_versions");
    indexer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &present)
        .await
        .expect("present");
    let original = version().fetch_one(&pool).await.expect("original stored version");
    indexer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &absent)
        .await
        .expect("removed");
    let count = || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM projection.private_current");
    assert_eq!(count().fetch_one(&pool).await.expect("not current"), 0);
    indexer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut current, AUTHOR), &returned)
        .await
        .expect("reappeared");
    assert_eq!(listed(private.as_ref()).await.len(), 5); // three evidence, one body and key
    drop(indexer);
    for rebuild in [false, true] {
        if rebuild {
            projection::rebuild(&pool, &all)
                .await
                .expect("rebuild removal evidence");
        }
        assert_eq!(
            version()
                .fetch_all(&pool)
                .await
                .expect("one immutable version")
                .as_slice(),
            std::slice::from_ref(&original)
        );
        let current_cid: String = sqlx::query_scalar("SELECT cid FROM projection.private_current")
            .fetch_one(&pool)
            .await
            .expect("same CID is current again");
        assert_eq!(current_cid, original.0);
        let marker: (String, String, String, String, String, String, i64) = sqlx::query_as(
            "SELECT space, generation, repo, collection, rkey, last_removed_rev, last_removed_seq \
             FROM projection.private_removals",
        )
        .fetch_one(&pool)
        .await
        .expect("removal remains known");
        assert_eq!(
            marker,
            (
                current.space.space_ref(),
                "12".into(),
                AUTHOR.into(),
                Post::NSID.into(),
                RECORD.into(),
                "3k5c5oqqa2232".into(),
                1
            )
        );
    }
}
