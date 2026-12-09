use std::sync::Mutex;

use motet_lexicons::at_motet_pilot_scene::Scene;
use sqlx::PgPool;

use super::*;
use crate::archive::ArchivedBatch;
use crate::archive::private::selective::Evidence;
use crate::indexer::AuthorRetentionBudget;

const SECOND: &str = "3k5c5oqqa2227";
const LATER: &str = "3k5c5oqqa2232";
const RETURNED: &str = "3k5c5oqqa2233";
const PENDING: &str = "a distinct pending author passage that must not be stored";

fn admission(audience: &SpaceGeneration, post: &SerializedRecord, place: u64) -> SerializedRecord {
    let uri = format!("{}/{AUTHOR}/{}/{}", audience.space.space_ref(), Post::NSID, post.rkey);
    SerializedRecord::encode(
        Admission::NSID,
        &post.rkey,
        &json!({"$type": Admission::NSID, "post": {"uri": uri, "cid": post.cid.to_string()},
            "author": AUTHOR, "scene": SCENE, "place": {"epoch": 0, "seq": place}, "authorityRev": 1,
            "createdAt": "2026-12-08T00:00:00Z"}),
    )
    .expect("World admission")
}

fn scene() -> SerializedRecord {
    SerializedRecord::encode(
        Scene::NSID,
        SCENE,
        &json!({"$type": Scene::NSID, "title": SECRET,
        "state": "open", "cast": [AUTHOR], "openedBy": AUTHOR, "createdAt": "2026-12-08T00:00:00Z"}),
    )
    .expect("private scene")
}

struct Fixture {
    archive: Archive,
    pool: PgPool,
    private: Arc<dyn ObjectStore>,
    ordinary: Arc<dyn ObjectStore>,
    store: Arc<PrivateStore>,
    audit: Arc<Mutex<Vec<Path>>>,
    scope: SpaceGeneration,
}

impl Fixture {
    async fn new() -> Self {
        let pool = motet_testkit::services::database().await;
        let private = motet_testkit::services::bucket();
        let ordinary = motet_testkit::services::bucket();
        let audit = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::new(archive(Arc::new(LostPutReply {
            backing: Arc::clone(&private),
            prefix: "unused/",
            reconcile_unavailable: false,
            audit: Some(Arc::clone(&audit)),
        })));
        let archive = Archive::new(Arc::clone(&ordinary), "archive").with_private_store(Arc::clone(&store));
        Self {
            archive,
            pool,
            private,
            ordinary,
            store,
            audit,
            scope: audience(SCENE, 12),
        }
    }

    fn take_paths(&self) -> Vec<Path> {
        std::mem::take(&mut *self.audit.lock().expect("fixture audit"))
    }

    async fn writer(&self) -> Indexer {
        Indexer::start(self.pool.clone(), &self.archive)
            .await
            .expect("open private archive")
    }

    async fn world(&mut self, writer: &mut Indexer, rev: &str, posts: &[&SerializedRecord]) -> Seq {
        let mut records: Vec<_> = (1..)
            .zip(posts)
            .map(|(place, post)| admission(&self.scope, post, place))
            .collect();
        records.push(scene());
        records.sort_by_cached_key(SerializedRecord::path);
        let snapshot = verified_fixture(&self.scope, WORLD, rev, records).await;
        writer
            .ingest_private(PrivateIngestScope::new(&mut self.scope, WORLD), &snapshot)
            .await
            .expect("stage World")
    }

    async fn evidence(&self, seq: Seq) -> (Locator, Evidence) {
        let entries = self
            .archive
            .batches_from(seq)
            .await
            .expect("archive from checked position");
        let Some((position, ArchivedBatch::Selective(locator))) = entries.first() else {
            panic!("expected V3");
        };
        assert_eq!(*position, seq);
        let (_, proof) = self
            .store
            .read_selective(seq, *locator)
            .await
            .expect("read authenticated V3");
        (*locator, proof)
    }

    async fn author_snapshot(&mut self, writer: &mut Indexer, snapshot: &VerifiedSceneRepo) -> Seq {
        writer
            .ingest_private(PrivateIngestScope::new(&mut self.scope, AUTHOR), snapshot)
            .await
            .expect("stage author set")
    }

    async fn retain(
        &mut self,
        writer: &mut Indexer,
        snapshot: &VerifiedSceneRepo,
        post: &SerializedRecord,
    ) -> Result<Seq, IndexError> {
        writer
            .retain_private_author(
                PrivateIngestScope::new(&mut self.scope, AUTHOR),
                snapshot,
                &post.rkey,
                &post.cid.to_string(),
                &mut AuthorRetentionBudget::default(),
            )
            .await
    }

    async fn bodies(&self) -> Vec<Vec<u8>> {
        let plan = projection::private_scene::plan(&self.pool, &self.scope, None)
            .await
            .expect("build admitted page")
            .expect("scene is present");
        let mut bodies = Vec::new();
        for (_, body) in plan.places {
            let body = body.expect("admitted and present");
            let bytes = self
                .store
                .read_payload(&body.scope, &body.pin, body.locator)
                .await
                .expect("verify exact retained body");
            bodies.push(bytes.to_vec());
        }
        bodies
    }
}

fn retention_denied(error: &IndexError) {
    assert!(matches!(
        error,
        IndexError::Projection(ProjectionError::PrivateArchive(PrivateArchiveError::Retention))
    ));
}

async fn admit_first(
    fixture: &mut Fixture,
    writer: &mut Indexer,
    a: &SerializedRecord,
    b: &SerializedRecord,
) -> VerifiedSceneRepo {
    assert_eq!(
        writer
            .ingest(&[Event::Identity {
                did: WORLD.into(),
                handle: Some("before.example".into())
            }])
            .await
            .unwrap(),
        0
    );
    assert_eq!(fixture.world(writer, REV, &[a]).await, 1);
    fixture.take_paths();
    let author = verified_fixture(&fixture.scope, AUTHOR, REV, vec![a.clone(), b.clone()]).await;
    assert_eq!(fixture.author_snapshot(writer, &author).await, 2);
    let (locator, event) = fixture.evidence(2).await;
    assert!(matches!(
        fixture.store.read_evidence(2, locator).await,
        Err(PrivateArchiveError::Envelope)
    ));
    let Evidence::AuthorSnapshot(set) = event else {
        panic!("expected set evidence");
    };
    assert_eq!(set.versions.len(), 2);
    assert_eq!(fixture.take_paths(), [locator.path("evidence")]);
    assert!(matches!(
        projection::private_scene::plan(&fixture.pool, &fixture.scope, None).await,
        Err(projection::private_scene::Error::Unavailable)
    ));
    retention_denied(
        &fixture
            .retain(writer, &author, b)
            .await
            .expect_err("pending pin cannot stage bytes"),
    );
    assert_eq!(fixture.take_paths(), []);
    assert_eq!(fixture.retain(writer, &author, a).await.expect("retain A"), 3);
    assert_exact_writes(fixture, 3).await;
    assert_eq!(fixture.bodies().await.as_slice(), std::slice::from_ref(&a.bytes));
    author
}

async fn assert_exact_writes(fixture: &Fixture, seq: Seq) -> Locator {
    let (evidence, event) = fixture.evidence(seq).await;
    let Evidence::RetainBody(body) = event else {
        panic!("expected retention evidence");
    };
    assert_eq!(
        fixture.take_paths(),
        [
            body.payload.path("payload"),
            body.payload.path("keys"),
            evidence.path("evidence")
        ]
    );
    body.payload
}

/// One private author head can contain an admitted and a pending version.
/// Full STAR evidence retains neither body; a later World decision unlocks
/// only its exact pin without changing the authenticated author head.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn pending_body_has_zero_writes_then_same_head_admission_replays() {
    let (a, b) = (body(), post_with_body(SECOND, PENDING));
    let mut fixture = Fixture::new().await;
    let mut writer = fixture.writer().await;
    let author = admit_first(&mut fixture, &mut writer, &a, &b).await;
    assert_eq!(fixture.world(&mut writer, LATER, &[&a, &b]).await, 4);
    fixture.take_paths();
    assert_eq!(fixture.author_snapshot(&mut writer, &author).await, 2);
    assert_eq!(fixture.take_paths(), []);
    assert_eq!(fixture.retain(&mut writer, &author, &b).await.unwrap(), 5);
    let second_key = assert_exact_writes(&fixture, 5).await;
    assert_eq!(fixture.retain(&mut writer, &author, &b).await.unwrap(), 5);
    assert_eq!(fixture.take_paths(), []);
    assert_eq!(fixture.bodies().await, [a.bytes.clone(), b.bytes.clone()]);
    drop(writer);

    projection::rebuild(&fixture.pool, &fixture.archive)
        .await
        .expect("offline V1/V2/V3 rebuild");
    assert_eq!(fixture.take_paths(), []);
    assert_eq!(fixture.bodies().await, [a.bytes.clone(), b.bytes.clone()]);
    let mut writer = fixture.writer().await;
    fixture
        .private
        .delete(&second_key.path("keys"))
        .await
        .expect("simulate a missing retained key");
    assert!(matches!(
        fixture.retain(&mut writer, &author, &b).await,
        Err(IndexError::PrivateArchive(PrivateArchiveError::Missing))
    ));
    assert_eq!(fixture.take_paths(), []);
    let removed = verified_fixture(&fixture.scope, AUTHOR, LATER, vec![a.clone()]).await;
    let returned = verified_fixture(&fixture.scope, AUTHOR, RETURNED, vec![a, b.clone()]).await;
    fixture.author_snapshot(&mut writer, &removed).await;
    fixture.author_snapshot(&mut writer, &returned).await;
    assert!(
        fixture
            .take_paths()
            .iter()
            .all(|path| path.as_ref().starts_with("evidence/"))
    );
    retention_denied(
        &fixture
            .retain(&mut writer, &returned, &b)
            .await
            .expect_err("observed removal is permanent"),
    );
    assert_eq!(fixture.take_paths(), []);
}

/// If publishing a retain reference may have succeeded, restart must apply it
/// exactly once without generating or rewriting any payload or key.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn uncertain_retention_replays_without_rewriting_bodies() {
    let (a, b) = (body(), post_with_body(SECOND, PENDING));
    let mut fixture = Fixture::new().await;
    let mut writer = fixture.writer().await;
    let author = admit_first(&mut fixture, &mut writer, &a, &b).await;
    fixture.world(&mut writer, LATER, &[&a, &b]).await;
    fixture.take_paths();
    drop(writer);
    let faults = Arc::new(LostPutReply {
        backing: Arc::clone(&fixture.ordinary),
        prefix: "archive/",
        reconcile_unavailable: true,
        audit: None,
    });
    let uncertain = Archive::new(faults, "archive").with_private_store(Arc::clone(&fixture.store));
    let mut writer = Indexer::start(fixture.pool.clone(), &uncertain)
        .await
        .expect("already caught up");
    assert!(matches!(
        fixture.retain(&mut writer, &author, &b).await,
        Err(IndexError::Archive(ArchiveError::Unresolved(5)))
    ));
    assert!(matches!(writer.ingest(&[]).await, Err(IndexError::Poisoned)));
    assert_exact_writes(&fixture, 5).await;
    assert!(matches!(
        projection::private_scene::plan(&fixture.pool, &fixture.scope, None).await,
        Err(projection::private_scene::Error::Unavailable)
    ));
    drop(writer);
    let mut restarted = fixture.writer().await;
    assert_eq!(fixture.retain(&mut restarted, &author, &b).await.unwrap(), 5);
    assert_eq!(fixture.bodies().await, [a.bytes, b.bytes]);
    assert_eq!(fixture.take_paths(), []);
}

/// Replaying V2 preserves its historical locator but does not establish that
/// a current admission authorized storing the old author payload.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn legacy_archive_never_implies_adoption_and_other_generations_do_not_authorize() {
    let mut fixture = Fixture::new().await;
    let mut writer = fixture.writer().await;
    let record = body();
    fixture.world(&mut writer, REV, &[&record]).await;
    let old = verified_fixture(&fixture.scope, AUTHOR, REV, vec![record.clone()]).await;
    writer
        .ingest_v2_fixture(PrivateIngestScope::new(&mut fixture.scope, AUTHOR), &old)
        .await
        .expect("historic V2 author");
    fixture.take_paths();
    assert!(matches!(
        projection::private_scene::plan(&fixture.pool, &fixture.scope, None).await,
        Err(projection::private_scene::Error::Unavailable)
    ));
    retention_denied(
        &fixture
            .retain(&mut writer, &old, &record)
            .await
            .expect_err("do not adopt V2 ciphertext"),
    );
    assert_eq!(fixture.take_paths(), []);

    let old_sequence = fixture.author_snapshot(&mut writer, &old).await;
    assert_eq!(old_sequence, 1);
    fixture.scope.generation += 1;
    let foreign = verified_fixture(&fixture.scope, AUTHOR, REV, vec![record.clone()]).await;
    fixture.author_snapshot(&mut writer, &foreign).await;
    assert_eq!(fixture.take_paths().len(), 1);
    retention_denied(
        &fixture
            .retain(&mut writer, &foreign, &record)
            .await
            .expect_err("other incarnation has no admission"),
    );
    assert_eq!(fixture.take_paths(), []);
    let (_, legacy) = fixture
        .store
        .read_evidence(1, private_locator(&fixture.archive, 1).await)
        .await
        .unwrap();
    let old_payload = legacy.versions.first().expect("V2 locator").payload;
    fixture.world(&mut writer, REV, &[&record]).await;
    fixture.take_paths();
    let retained = fixture
        .retain(&mut writer, &foreign, &record)
        .await
        .expect("new generation's own exact admission");
    let new_payload = assert_exact_writes(&fixture, retained).await;
    assert_ne!(new_payload, old_payload);
    let pin = RecordPin::from_record(foreign.author_post(&record.rkey).expect("exact post"));
    assert!(matches!(
        fixture
            .store
            .read_payload(&RepoScope::for_job(&fixture.scope, AUTHOR), &pin, old_payload)
            .await,
        Err(PrivateArchiveError::Envelope)
    ));
    drop(writer);

    projection::rebuild(&fixture.pool, &fixture.archive)
        .await
        .expect("V2 and V3 replay");
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT retention, count(*) FROM projection.private_versions WHERE repo=$1 GROUP BY retention ORDER BY retention",
    ).bind(AUTHOR).fetch_all(&fixture.pool).await.expect("check replayed policy states");
    assert_eq!(counts, [(String::from("legacy"), 1), (String::from("retained"), 1)]);
    assert_eq!(fixture.take_paths(), []);
}

/// An author head may be nonempty and still predate the World’s admitted pin.
/// Neither an unobserved pin nor missing expected ciphertext is an empty page.
#[tokio::test]
#[ignore = "integration: uses isolated PostgreSQL and S3"]
async fn missing_admitted_pin_is_unavailable_not_an_empty_page() {
    let (a, b) = (body(), post_with_body(SECOND, PENDING));
    let mut fixture = Fixture::new().await;
    let mut writer = fixture.writer().await;
    fixture.world(&mut writer, REV, &[&b]).await;
    let older = verified_fixture(&fixture.scope, AUTHOR, REV, vec![a.clone()]).await;
    fixture.author_snapshot(&mut writer, &older).await;
    assert!(matches!(
        projection::private_scene::plan(&fixture.pool, &fixture.scope, None).await,
        Err(projection::private_scene::Error::Unavailable)
    ));

    let observed = verified_fixture(&fixture.scope, AUTHOR, LATER, vec![a, b.clone()]).await;
    fixture.author_snapshot(&mut writer, &observed).await;
    assert!(matches!(
        projection::private_scene::plan(&fixture.pool, &fixture.scope, None).await,
        Err(projection::private_scene::Error::Unavailable)
    ));
    fixture.take_paths();
    let position = fixture
        .retain(&mut writer, &observed, &b)
        .await
        .expect("retain exact B");
    let retained = assert_exact_writes(&fixture, position).await;
    assert_eq!(fixture.bodies().await, [b.bytes]);

    fixture
        .private
        .delete(&retained.path("keys"))
        .await
        .expect("simulate missing retained bytes");
    let page = projection::private_scene::plan(&fixture.pool, &fixture.scope, None)
        .await
        .expect("retained place remains known")
        .expect("scene is present");
    let reference = page
        .places
        .first()
        .and_then(|(_, body)| body.as_ref())
        .expect("missing data did not erase the pinned place");
    assert!(matches!(
        fixture
            .store
            .read_payload(&reference.scope, &reference.pin, reference.locator)
            .await,
        Err(PrivateArchiveError::Missing)
    ));
    assert_eq!(fixture.take_paths(), []);
}
