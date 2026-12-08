use atproto_space::sync::SerializedRecord;
use futures::TryStreamExt as _;
use motet_lexicons::{
    Record as _, at_motet_pilot_admission::Admission, at_motet_pilot_post::Post, group_opensocial_access::Access,
};
use serde_json::json;

use super::*;
use crate::private_spaces::snapshot::verified_fixture;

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
    SerializedRecord::encode(
        Post::NSID,
        RECORD,
        &json!({
            "$type": Post::NSID, "world": WORLD, "scene": SCENE, "body": SECRET,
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
            .read_payload(&scope, record)
            .await
            .expect("recover exact body"),
        body().bytes
    );
    for wrong in [
        RepoScope::for_job(&old, AUTHOR),
        RepoScope::for_job(&audience("3k5c5oqqa2223", 12), AUTHOR),
    ] {
        assert!(matches!(
            protected.read_payload(&wrong, record).await,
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

/// Inject a reply failure after the real private evidence PUT, at a point
/// where payloads, key wraps, and the evidence can all exist in object storage.
#[derive(Debug)]
struct LostEvidenceReply(Arc<dyn ObjectStore>);

impl fmt::Display for LostEvidenceReply {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("private fixture with a dropped evidence PUT response")
    }
}

#[async_trait::async_trait]
impl ObjectStore for LostEvidenceReply {
    async fn put_opts(
        &self,
        path: &Path,
        body: object_store::PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<object_store::PutResult> {
        let written = self.0.put_opts(path, body, opts).await?;
        if path.as_ref().starts_with("evidence/") {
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
        self.0.get_opts(path, opts).await
    }

    async fn put_multipart_opts(
        &self,
        path: &Path,
        opts: object_store::PutMultipartOptions,
    ) -> object_store::Result<Box<dyn object_store::MultipartUpload>> {
        self.0.put_multipart_opts(path, opts).await
    }

    fn delete_stream(
        &self,
        paths: futures::stream::BoxStream<'static, object_store::Result<Path>>,
    ) -> futures::stream::BoxStream<'static, object_store::Result<Path>> {
        self.0.delete_stream(paths)
    }

    fn list(
        &self,
        prefix: Option<&Path>,
    ) -> futures::stream::BoxStream<'static, object_store::Result<object_store::ObjectMeta>> {
        self.0.list(prefix)
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<object_store::ListResult> {
        self.0.list_with_delimiter(prefix).await
    }

    async fn copy_opts(&self, from: &Path, to: &Path, opts: object_store::CopyOptions) -> object_store::Result<()> {
        self.0.copy_opts(from, to, opts).await
    }
}

/// The private stage can hand no locator to the canonical writer on failure,
/// even when an ambiguous reply followed creation of all its encrypted objects.
#[tokio::test]
#[ignore = "integration: uses isolated S3"]
async fn failed_private_stage_cleans_its_real_writes_and_redacts_store_errors() {
    let private = motet_testkit::services::bucket();
    let ordinary = motet_testkit::services::bucket();
    let protected = archive(Arc::new(LostEvidenceReply(Arc::clone(&private))));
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
        protected.read_payload(&left_scope, left_version).await,
        Err(PrivateArchiveError::Envelope)
    ));
    protected.abandon(left_stage).await;
    assert!(protected.read_payload(&right_scope, right_version).await.is_ok());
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
        protected.read_payload(&scope, pin).await,
        Err(PrivateArchiveError::Read)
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
