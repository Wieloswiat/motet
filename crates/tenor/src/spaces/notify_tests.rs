//! Notification properties through the real shard transaction and replay boundary.

use bytes::Bytes;
use object_store::ObjectStore;
use object_store::memory::InMemory;

use super::*;
use crate::keys::MasterKey;
use crate::shard::{self, Options, Shard, TxnError};
use crate::spaces::{self, ProfileInput};

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const OWNER: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const OUTSIDER: &str = "did:plc:cccccccccccccccccccccccc";
const SYNCER: &str = "test-syncer-registration";

fn space() -> SpaceUri {
    format!("at:space/{WORLD}/at.motet.pilot.space.scene/notifications")
        .parse()
        .unwrap()
}

async fn open(store: &Arc<dyn ObjectStore>) -> Shard {
    Shard::open(
        Arc::clone(store),
        "notifications",
        Arc::new(MasterKey::from_bytes(&[19; 32])),
    )
    .await
    .unwrap()
}

async fn fixture(subscribe: bool) -> (Arc<dyn ObjectStore>, Handle) {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let handle = shard::spawn(
        open(&store).await,
        Options {
            max_batch: 16,
            checkpoint_every: Duration::from_secs(3600),
        },
    );
    handle.run(Setup { subscribe }).await.unwrap().unwrap();
    (store, handle)
}

struct Setup {
    subscribe: bool,
}

impl Op for Setup {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        txn.begin_world(world.clone(), 1)
            .map_err(|error| SpaceError::Invalid(error.to_string()))?;
        txn.generate_key(&world, Purpose::Signing).map_err(TxnError::from)?;
        txn.generate_key(&world, Purpose::Kem).map_err(TxnError::from)?;
        crate::repo::genesis(txn, &world).await?;
        spaces::bootstrap(txn, &world, &Did::new(OWNER), ProfileInput::default()).await?;
        spaces::create(txn, &space(), spaces::owner_access(false), false).await?;
        if self.subscribe {
            subscribe(txn).await?;
        }
        Ok(())
    }
}

async fn subscribe(txn: &mut Txn<'_>) -> Result<(), SpaceError> {
    subscribe_until(txn, now_ms()? / 1000 + 600, "test-credential").await
}

async fn subscribe_until(txn: &mut Txn<'_>, expires: u64, jti: &str) -> Result<(), SpaceError> {
    let registration = Registration {
        endpoint: "https://syncer.example".into(),
        token: "syncer-issued-secret".into(),
        generation: info_txn(txn, &space()).await?.generation,
        credential_jti: jti.into(),
        expires,
        expiry_notified: false,
    };
    txn.put(
        keys::space_notify_registration(&space(), SYNCER),
        encode(&registration)?,
    );
    Ok(())
}

fn payload(writer: &str, rev: &str, data: u8) -> NotifyRepoUpdate {
    NotifyRepoUpdate {
        space: space().to_string(),
        repo: writer.into(),
        repo_rev: rev.into(),
        data: LexBytes(vec![data; 32]),
    }
}

async fn list_writers(handle: &Handle, cursor: Option<&str>, limit: usize) -> WritersPage {
    handle
        .run(List {
            cursor: cursor.map(str::to_owned),
            limit,
        })
        .await
        .unwrap()
        .unwrap()
}

struct List {
    cursor: Option<String>,
    limit: usize,
}

impl Op for List {
    type Output = WritersPage;
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<WritersPage, SpaceError> {
        list_writers_txn(txn, &space(), self.cursor.as_deref(), self.limit).await
    }
}

fn syncer_update(intent: Intent) -> SpaceUpdate {
    let Notification::Syncer { update, .. } = intent.notification else {
        panic!("expected syncer notification");
    };
    update
}

fn repo_revision(update: &SpaceUpdate) -> &str {
    let SpaceUpdate::RepoWrite { repo_rev, .. } = update else {
        panic!("expected repoWrite");
    };
    repo_rev
}

struct Receive(NotifyRepoUpdate);

impl Op for Receive {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let issuer = self.0.repo.clone();
        receive_write(txn, &space(), &issuer, WORLD, self.0).await
    }
}

async fn pending(reader: &Reader) -> Vec<(Bytes, Bytes)> {
    reader.scan(keys::SPACE_NOTIFY_OUTBOX, None, usize::MAX).await.unwrap()
}

/// Refusing write access must leave both tracking and forwarding untouched.
/// This catches sequencing or enqueueing before the authority checks the writer.
#[tokio::test]
async fn denied_notify_write_records_nothing() {
    let (_store, handle) = fixture(true).await;
    let before = list_writers(&handle, None, 100).await;
    let result = handle
        .run(Receive(payload(OUTSIDER, &Tid::new().to_string(), 9)))
        .await
        .unwrap();
    assert!(matches!(result, Err(SpaceError::NotAuthorized)));
    assert!(
        handle
            .reader()
            .get(&keys::space_notify_writer(&space(), OUTSIDER))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(pending(handle.reader()).await, []);
    let after = list_writers(&handle, None, 100).await;
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(after).unwrap()
    );
}

/// Reordered deliveries preserve each writer's greatest revision and enqueue each advance once.
/// Removing the monotonic guard would overwrite the digest and send three notifications.
#[tokio::test]
async fn duplicate_and_older_revisions_do_not_enqueue_again() {
    let (_store, handle) = fixture(true).await;
    let rev = Tid::new();
    handle
        .run(Receive(payload(WORLD, &rev.to_string(), 7)))
        .await
        .unwrap()
        .unwrap();
    let before = pending(handle.reader()).await;
    assert_eq!(before.len(), 1);
    let older = Tid::from_parts(rev.timestamp_micros() - 1, 0);
    for repeated in [rev, older, rev] {
        handle
            .run(Receive(payload(WORLD, &repeated.to_string(), 99)))
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(pending(handle.reader()).await, before);
    let page = list_writers(&handle, None, 1).await;
    assert_eq!(page.repos.len(), 1);
    assert_eq!(repo_revision(&page.repos[0]), rev.to_string());
    assert!(matches!(&page.repos[0], SpaceUpdate::RepoWrite { data, .. } if data.0 == vec![7; 32]));
    assert_eq!(page.cursor.as_deref(), page.repos[0].space_rev());

    let next = Tid::next_after(&rev);
    handle
        .run(Receive(payload(WORLD, &next.to_string(), 8)))
        .await
        .unwrap()
        .unwrap();
    let pending = pending(handle.reader()).await;
    assert_eq!(pending.len(), 2);
    let first: Intent = decode(&pending[0].1).unwrap();
    let second: Intent = decode(&pending[1].1).unwrap();
    let first = syncer_update(first);
    let second = syncer_update(second);
    assert!(
        matches!(&second, SpaceUpdate::RepoWrite { prev_space_rev, .. } if prev_space_rev.as_deref() == first.space_rev())
    );
    assert!(second.space_rev() > first.space_rev());
    let page = list_writers(&handle, page.cursor.as_deref(), 100).await;
    assert_eq!(
        page.repos.len(),
        1,
        "a previously seen writer is visible after its next advance"
    );
    assert_eq!(repo_revision(&page.repos[0]), next.to_string());
}

/// A crash after acknowledging a write cannot lose its undelivered notification.
/// This catches an in-memory queue or an enqueue performed after the durable Op.
#[tokio::test]
async fn reopening_preserves_pending_notifications_and_writer_revisions() {
    let (store, handle) = fixture(true).await;
    let rev = Tid::new().to_string();
    handle.run(Receive(payload(WORLD, &rev, 3))).await.unwrap().unwrap();
    let before = pending(handle.reader()).await;
    assert_eq!(before.len(), 1);
    drop(handle);
    let reopened = open(&store).await;
    assert_eq!(pending(&reopened.reader()).await, before);
    let page = list_writers(
        &shard::spawn(
            reopened,
            Options {
                max_batch: 16,
                checkpoint_every: Duration::from_secs(3600),
            },
        ),
        None,
        100,
    )
    .await;
    assert_eq!(repo_revision(&page.repos[0]), rev);
}

/// A queued request may not be sent after its registration expires, even if it was due earlier.
/// This catches checking only `due_ms`, or using the live credential's expiry instead of registration expiry.
#[tokio::test]
async fn registration_deadline_retires_a_queued_write_without_delivery() {
    let (_store, handle) = fixture(true).await;
    handle
        .run(Receive(payload(WORLD, &Tid::new().to_string(), 1)))
        .await
        .unwrap()
        .unwrap();
    let rows = pending(handle.reader()).await;
    let intent: Intent = decode(&rows[0].1).unwrap();
    let result = handle
        .run(Prepare {
            key: rows[0].0.to_vec(),
            now_ms: intent.deadline_ms,
        })
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_none());
    assert_eq!(pending(handle.reader()).await, []);
}

struct Delete;

impl Op for Delete {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        spaces::delete(txn, &space()).await
    }
}

struct RestoreLegacyReplacement;

impl Op for RestoreLegacyReplacement {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        // Model a replacement from before tombstones permanently reserved the URI.
        txn.delete(keys::space_info(&space()));
        spaces::create(txn, &space(), spaces::owner_access(false), false).await?;
        subscribe(txn).await
    }
}

/// Deletion delivery belongs to one lifetime, not merely to the URI.
/// This catches an old attempt deleting a new queue row or notifying after recreation.
#[tokio::test]
async fn recreation_cancels_old_deletion_and_late_completion_keeps_new_deletion() {
    let (_store, handle) = fixture(true).await;
    handle.run(Delete).await.unwrap().unwrap();
    let first = pending(handle.reader()).await;
    assert_eq!(first.len(), 1);
    let first_key = first[0].0.to_vec();
    let old: Intent = decode(&first[0].1).unwrap();
    assert!(matches!(
        old.notification,
        Notification::Syncer {
            update: SpaceUpdate::Deleted,
            ..
        }
    ));
    handle.run(RestoreLegacyReplacement).await.unwrap().unwrap();
    let current = spaces::info(handle.reader(), &space()).await.unwrap();
    assert!(!current.deleted);
    assert_ne!(current.generation, old.generation);
    let canceled = handle
        .run(Prepare {
            key: first_key.clone(),
            now_ms: now_ms().unwrap(),
        })
        .await
        .unwrap()
        .unwrap();
    assert!(canceled.is_none());

    handle.run(Delete).await.unwrap().unwrap();
    let new = pending(handle.reader()).await;
    assert_eq!(new.len(), 1);
    let newer: Intent = decode(&new[0].1).unwrap();
    assert_eq!(newer.generation, current.generation);
    handle
        .run(Finish {
            key: first_key,
            intent: old,
            result: Delivery::Retry("late transport failure".into()),
            now_ms: now_ms().unwrap(),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending(handle.reader()).await, new);
}

/// A temporary refusal retains the intent, with bounded backoff; a terminal refusal removes it.
/// This catches losing queued retries or a stale completion scheduling an attempt after the deadline.
#[tokio::test]
async fn retries_back_off_without_outliving_the_registration() {
    let (_store, handle) = fixture(true).await;
    handle
        .run(Receive(payload(WORLD, &Tid::new().to_string(), 1)))
        .await
        .unwrap()
        .unwrap();
    let rows = pending(handle.reader()).await;
    let intent: Intent = decode(&rows[0].1).unwrap();
    let now = now_ms().unwrap();
    handle
        .run(Finish {
            key: rows[0].0.to_vec(),
            intent,
            result: Delivery::Retry("HTTP 503".into()),
            now_ms: now,
        })
        .await
        .unwrap()
        .unwrap();
    let retried = pending(handle.reader()).await;
    assert_eq!(retried.len(), 1);
    let intent: Intent = decode(&retried[0].1).unwrap();
    assert!((30_000..=60_000).contains(&(intent.due_ms - now)));
    assert_eq!(intent.attempts, 1);
    let deadline = intent.deadline_ms;
    handle
        .run(Finish {
            key: retried[0].0.to_vec(),
            intent,
            result: Delivery::Retry("HTTP 429".into()),
            now_ms: deadline - 1,
        })
        .await
        .unwrap()
        .unwrap();
    let last = pending(handle.reader()).await;
    let intent: Intent = decode(&last[0].1).unwrap();
    assert_eq!(intent.due_ms, deadline);
    handle
        .run(Finish {
            key: last[0].0.to_vec(),
            intent,
            result: Delivery::Terminal("HTTP 501".into()),
            now_ms: deadline - 1,
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending(handle.reader()).await, []);
}

struct Revoke {
    issuer: &'static str,
}

impl Op for Revoke {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        receive_revocation(txn, &space(), self.issuer, &["same-jti".into()]).await
    }
}

/// Only the issuing authority can revoke, and a JTI is scoped to one Space.
/// This catches treating a claimed body identity as authority or a JTI as globally unique.
#[tokio::test]
async fn revocation_is_authority_authenticated_and_space_scoped() {
    let (_store, handle) = fixture(false).await;
    assert!(matches!(
        handle.run(Revoke { issuer: OUTSIDER }).await.unwrap(),
        Err(SpaceError::NotAuthorized)
    ));
    assert!(!is_revoked(handle.reader(), &space(), "same-jti").await.unwrap());
    handle.run(Revoke { issuer: WORLD }).await.unwrap().unwrap();
    assert!(is_revoked(handle.reader(), &space(), "same-jti").await.unwrap());
    let other = spaces::world_space(&Did::new(WORLD), spaces::META).unwrap();
    assert!(!is_revoked(handle.reader(), &other, "same-jti").await.unwrap());
}

struct QueueRevocation {
    expires: i64,
}

impl Op for QueueRevocation {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        queue_revocation(txn, &space(), "revoked-jti", self.expires).await
    }
}

/// A registration made before protection must not forward subsequent private
/// activity. Blocking every delivery would also strand credential revocations.
#[tokio::test]
async fn protected_worlds_retire_queued_updates_but_still_revoke_credentials() {
    use crate::shard::{Entry, Mutation, Write};

    let (_store, handle) = fixture(true).await;
    handle
        .run(Receive(payload(OWNER, &Tid::new().to_string(), 4)))
        .await
        .unwrap()
        .unwrap();
    let expires = i64::try_from(now_ms().unwrap() / 1000).unwrap() + 600;
    handle.run(QueueRevocation { expires }).await.unwrap().unwrap();
    let rows = pending(handle.reader()).await;
    assert_eq!(rows.len(), 2);
    let prepare = |key: &[u8]| {
        handle.run(Prepare {
            key: key.to_vec(),
            now_ms: now_ms().unwrap(),
        })
    };
    for (key, _) in &rows {
        assert!(prepare(key).await.unwrap().unwrap().is_some());
    }
    let protect = Entry::Write(Write {
        mutations: vec![Mutation {
            key: keys::members_only_scenes(&Did::new(WORLD)).into(),
            value: Some(Bytes::from_static(b"v1")),
        }],
        events: vec![],
    });
    handle.submit(protect).await.unwrap().unwrap();
    for (key, value) in rows {
        let queued: Intent = decode(&value).unwrap();
        let prepared = prepare(&key).await.unwrap().unwrap();
        assert_eq!(
            prepared.is_some(),
            matches!(queued.notification, Notification::Revoked { .. })
        );
    }
    assert_eq!(pending(handle.reader()).await.len(), 1);
    assert!(
        handle
            .reader()
            .get(&keys::space_notify_registration(&space(), SYNCER))
            .await
            .unwrap()
            .is_none()
    );
}

/// An unresolved repo host remains owed a revocation until that credential expires.
/// This catches dropping an unresolved destination or retrying against the longer subscription lifetime.
#[tokio::test]
async fn revocations_keep_unresolved_hosts_until_the_credential_deadline() {
    let (_store, handle) = fixture(false).await;
    handle
        .run(Receive(payload(OWNER, &Tid::new().to_string(), 4)))
        .await
        .unwrap()
        .unwrap();
    let expires = i64::try_from(now_ms().unwrap() / 1000).unwrap() + 600;
    handle.run(QueueRevocation { expires }).await.unwrap().unwrap();
    let rows = pending(handle.reader()).await;
    assert_eq!(rows.len(), 1);
    let intent: Intent = decode(&rows[0].1).unwrap();
    assert_eq!(intent.audience, OWNER);
    assert!(intent.endpoint.is_none(), "endpoint resolution belongs outside the Op");
    assert!(matches!(intent.notification, Notification::Revoked { .. }));
    assert_eq!(intent.deadline_ms, u64::try_from(expires).unwrap() * 1000);
    let result = handle
        .run(Prepare {
            key: rows[0].0.to_vec(),
            now_ms: intent.deadline_ms,
        })
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_none());
    assert_eq!(pending(handle.reader()).await, []);
    assert!(is_revoked(handle.reader(), &space(), "revoked-jti").await.unwrap());
}

/// A future revision must not pin the writer beyond every honest update.
/// This catches applying the monotonic upsert before checking the five-minute clock allowance.
#[tokio::test]
async fn future_revision_is_refused_before_it_can_pin_the_writer() {
    let (_store, handle) = fixture(true).await;
    let future = Tid::from_parts((now_ms().unwrap() + 86_400_000) * 1000, 0);
    let result = handle
        .run(Receive(payload(WORLD, &future.to_string(), 5)))
        .await
        .unwrap();
    assert!(matches!(result, Err(SpaceError::FutureRev)));
    assert_eq!(pending(handle.reader()).await, []);
    let honest = Tid::new().to_string();
    handle.run(Receive(payload(WORLD, &honest, 6))).await.unwrap().unwrap();
    let page = list_writers(&handle, None, 100).await;
    assert_eq!(repo_revision(&page.repos[0]), honest);
}

struct MembershipChange(bool);

impl Op for MembershipChange {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let write = if self.0 {
            SpaceWrite::create(
                Membership::NSID,
                OWNER,
                &Membership {
                    created_at: atproto_record::datetime::Datetime::now().into_string(),
                    member: OWNER.into(),
                    roles: vec![spaces::OWNER_ROLE.into()],
                    extra: serde_json::Map::new(),
                },
            )?
        } else {
            SpaceWrite {
                action: atproto_space::space_repo::OpAction::Delete,
                collection: Membership::NSID.into(),
                rkey: OWNER.into(),
                value: None,
                swap: None,
            }
        };
        let members = spaces::world_space(&Did::new(WORLD), spaces::MEMBERS)?;
        spaces::write_as_world(txn, &members, vec![write]).await?;
        Ok(())
    }
}

/// Membership removal advances catch-up and replaces a live writer until a genuinely newer write.
/// Catches merely hiding the row, leaking its old revision, or accepting a delayed duplicate.
#[tokio::test]
async fn removal_survives_catchup_and_delayed_duplicate_until_a_new_write() {
    let (_store, handle) = fixture(true).await;
    let old = Tid::new();
    handle
        .run(Receive(payload(OWNER, &old.to_string(), 1)))
        .await
        .unwrap()
        .unwrap();
    let before = list_writers(&handle, None, 100).await;
    handle.run(MembershipChange(false)).await.unwrap().unwrap();
    assert!(matches!(
        handle.run(Receive(payload(OWNER, &old.to_string(), 1))).await.unwrap(),
        Err(SpaceError::NotAuthorized)
    ));
    handle.run(MembershipChange(true)).await.unwrap().unwrap();
    handle
        .run(Receive(payload(OWNER, &old.to_string(), 1)))
        .await
        .unwrap()
        .unwrap();
    let removed = list_writers(&handle, before.cursor.as_deref(), 100).await;
    assert!(removed.cursor > before.cursor);
    let update = serde_json::json!({
        "$type": "com.atproto.space.defs#repoRemoved",
        "repo": OWNER,
        "spaceRev": removed.cursor,
    });
    assert_eq!(
        serde_json::to_value(&removed).unwrap(),
        serde_json::json!({ "repos": [update], "cursor": removed.cursor })
    );
    let rows = pending(handle.reader()).await;
    assert_eq!(rows.len(), 2);
    let intent: Intent = decode(&rows[1].1).unwrap();
    let mut update = update;
    update["prevSpaceRev"] = serde_json::to_value(before.cursor).unwrap();
    let notice: serde_json::Value = serde_json::from_slice(&intent.notification.body(&space()).unwrap()).unwrap();
    assert_eq!(
        notice,
        serde_json::json!({ "space": space(), "token": "syncer-issued-secret", "update": update })
    );
    let fresh = Tid::next_after(&old).to_string();
    handle.run(Receive(payload(OWNER, &fresh, 2))).await.unwrap().unwrap();
    let updated = list_writers(&handle, removed.cursor.as_deref(), 100).await;
    assert_eq!(updated.repos.len(), 1);
    assert_eq!(repo_revision(&updated.repos[0]), fresh);
}

struct SubscribeUntil {
    expires: u64,
    jti: &'static str,
}

impl Op for SubscribeUntil {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        subscribe_until(txn, self.expires, self.jti).await
    }
}

/// A lapsed registration gets a single reliable expiry notice and can still learn of deletion.
/// Catches forwarding data on expiry, sending a notice on every write, or notifying only live syncers.
#[tokio::test]
async fn lapsed_registration_gets_one_expiry_notice_and_deletion() {
    let (_store, handle) = fixture(false).await;
    handle
        .run(SubscribeUntil {
            expires: 0,
            jti: "expired",
        })
        .await
        .unwrap()
        .unwrap();
    let first = Tid::new();
    for rev in [first, Tid::next_after(&first)] {
        handle
            .run(Receive(payload(WORLD, &rev.to_string(), 7)))
            .await
            .unwrap()
            .unwrap();
    }
    let rows = pending(handle.reader()).await;
    assert_eq!(rows.len(), 1);
    let intent: Intent = decode(&rows[0].1).unwrap();
    assert_eq!(intent.deadline_ms - intent.due_ms, NOTICE_RETENTION_MS);
    assert!(matches!(syncer_update(intent), SpaceUpdate::RegistrationExpired { .. }));
    handle.run(Delete).await.unwrap().unwrap();
    let rows = pending(handle.reader()).await;
    let notices = rows.iter().map(|(_, row)| syncer_update(decode(row).unwrap()));
    assert!(notices.into_iter().any(|update| matches!(update, SpaceUpdate::Deleted)));
}

/// The refusal of an older expiry notice must not cancel a renewal with the same pair.
/// Catches withdrawing by registration ID alone after network I/O crosses a renewal.
#[tokio::test]
async fn refused_expiry_notice_does_not_withdraw_a_renewed_registration() {
    let (_store, handle) = fixture(false).await;
    handle
        .run(SubscribeUntil {
            expires: 0,
            jti: "expired",
        })
        .await
        .unwrap()
        .unwrap();
    let first = Tid::new();
    handle
        .run(Receive(payload(WORLD, &first.to_string(), 1)))
        .await
        .unwrap()
        .unwrap();
    let rows = pending(handle.reader()).await;
    let intent = decode(&rows[0].1).unwrap();
    handle
        .run(SubscribeUntil {
            expires: now_ms().unwrap() / 1000 + 60,
            jti: "renewed",
        })
        .await
        .unwrap()
        .unwrap();
    handle
        .run(Finish {
            key: rows[0].0.to_vec(),
            intent,
            result: Delivery::Terminal("HTTP 400".into()),
            now_ms: now_ms().unwrap(),
        })
        .await
        .unwrap()
        .unwrap();
    let next = Tid::next_after(&first);
    handle
        .run(Receive(payload(WORLD, &next.to_string(), 2)))
        .await
        .unwrap()
        .unwrap();
    let rows = pending(handle.reader()).await;
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        syncer_update(decode(&rows[0].1).unwrap()),
        SpaceUpdate::RepoWrite { .. }
    ));
}
