use chrono::{Duration, Utc};
use serde_json::{Value, json};

use super::super::reader_tests::fixture_audience;
use super::*;
use crate::private_spaces::access::{ReaderLease, VerificationResult};

const ALICE: &str = "did:web:alice.example";
const BOB: &str = "did:web:bob.example";

fn input(body: &Value) -> Input {
    let mut input = Input {
        body: serde_json::to_vec(body).unwrap().into(),
        ..Input::default()
    };
    input.headers.insert("x-motet-account", ALICE.parse().unwrap());
    input
}

/// A delayed tab must name the active actor and one exact action. Accepting
/// null as omission could recreate a discarded draft or hide a bad revision.
#[tokio::test]
async fn only_an_explicit_save_can_carry_prose_for_the_displayed_actor() {
    let store = SessionStore::new(PgPool::connect_lazy("postgres://localhost").unwrap(), [6; 32]);
    let parse = |input: &Input| Draft::parse(ALICE, input, &store);
    let id = Uuid::new_v4();
    let revision = Uuid::new_v4();
    let body = "é".repeat(MAX_BYTES / 2);
    let mut save = json!({"action":"save", "actor":ALICE, "id":id, "body":body});
    assert!(matches!(parse(&input(&save)).unwrap().usage(), SceneUse::Post));
    let mut wrong = input(&save);
    wrong.headers.remove("x-motet-account");
    assert!(matches!(parse(&wrong), Err(XrpcError::AuthRequired)));
    wrong.headers.insert("x-motet-account", BOB.parse().unwrap());
    assert!(matches!(parse(&wrong), Err(XrpcError::AuthRequired)));
    drop(wrong);
    save["revision"] = json!(revision);
    assert!(parse(&input(&save)).is_ok());
    for invalid in [
        json!({"action":"save", "actor":ALICE, "id":id, "body":format!("{body}!")}),
        json!({"action":"save", "actor":ALICE, "id":id, "body":" \n"}),
        json!({"action":"save", "actor":ALICE, "id":id, "body":"text", "revision":null}),
        json!({"action":"save", "actor":ALICE, "id":id, "body":"text", "register":"in-character"}),
        json!({"action":"save", "actor":BOB, "id":id, "body":"text"}),
        json!({"action":"delete", "actor":ALICE, "id":id}),
        json!({"action":"delete", "actor":ALICE, "id":id, "revision":revision, "body":null}),
        json!({"action":"get", "actor":ALICE, "id":id, "body":"text"}),
        json!({"action":"get", "actor":ALICE, "id":id, "revision":revision}),
    ] {
        assert!(parse(&input(&invalid)).is_err());
    }
}

/// Moving a sealed row to another reader, scene, generation or purpose must
/// fail, even if the destination can deserialize the same payload.
#[tokio::test]
async fn a_draft_cannot_follow_a_copied_row_or_double_as_a_directory_cursor() {
    let store = SessionStore::new(PgPool::connect_lazy("postgres://localhost").unwrap(), [7; 32]);
    let scene = fixture_audience().space.space_ref();
    let key = store.draft_id(ALICE, &scene, 1);
    let saved = Saved {
        revision: Uuid::new_v4(),
        body: "private prose".into(),
    };
    for other in [
        store.draft_id(BOB, &scene, 1),
        store.draft_id(ALICE, &format!("{scene}3"), 1),
        store.draft_id(ALICE, &scene, 2),
    ] {
        let bytes = store.seal_draft(&key, &saved).unwrap();
        assert!(store.open_draft::<Saved>(&other, bytes).is_err());
    }
    let bytes = store.seal_draft(&key, &saved).unwrap();
    assert!(store.open_directory::<Saved>(&key, bytes).is_err());
}

// Exercise the local commit boundary after the remote checks. This placeholder
// choice is never used to open a scene or authorize a browser request.
struct Device<'a> {
    pool: &'a PgPool,
    store: &'a SessionStore,
    session: SessionRef,
    id: Uuid,
}

impl<'a> Device<'a> {
    async fn login(pool: &'a PgPool, store: &'a SessionStore) -> Self {
        let cookie = store
            .create_session(&json!({"did":ALICE}), Utc::now() + Duration::hours(1))
            .await
            .unwrap();
        let session = SessionRef::from_cookie(&cookie).unwrap();
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO service.members_scene_continuations (session_id, id, expires_at, purpose, status, sealed)
             VALUES ($1, $2, clock_timestamp() + INTERVAL '1 hour', 'post', 'ready', ''::bytea)",
        )
        .bind(session.as_bytes())
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        Self {
            pool,
            store,
            session,
            id,
        }
    }

    async fn stage(&self, mut fields: Value) -> DraftReply {
        fields["actor"] = json!(ALICE);
        fields["id"] = json!(self.id);
        let draft = Draft::parse(ALICE, &input(&fields), self.store).unwrap();
        let audience = fixture_audience();
        let (response, change) = draft.prepare(self.pool, &self.session, &audience).await.unwrap();
        let mut lease = ReaderLease::new(ALICE.into(), audience.clone());
        let check = lease.start_verification(0);
        lease.finish_verification(check, VerificationResult::Granted { expires_at_millis: 100 });
        let permit = lease.permit(Some(ALICE), &audience, true, 1).unwrap();
        let bytes = response
            .release(&lease, &permit, Some(ALICE), &audience, true, 1)
            .unwrap();
        DraftReply { bytes, change }
    }

    async fn commit(&self, reply: DraftReply) -> Result<Value, XrpcError> {
        let tx = self.pool.begin().await.unwrap();
        reply.change.commit(tx, self.store, self.session).await?;
        Ok(serde_json::from_slice(&reply.bytes).unwrap())
    }

    async fn run(&self, fields: Value) -> Result<Value, XrpcError> {
        self.commit(self.stage(fields).await).await
    }
}

fn conflict(result: Result<Value, XrpcError>) {
    assert!(matches!(
        result.unwrap_err(),
        XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "Conflict",
            ..
        }
    ));
}

/// A lost save reply can be recovered by loading from another session. A
/// stale tab must not overwrite, delete or return a superseded revision.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn two_devices_cannot_lose_a_draft_to_a_retry_or_a_late_load() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [4; 32]);
    let one = Device::login(&pool, &store).await;
    let two = Device::login(&pool, &store).await;
    let prose = "  #text[é]\r\nnext line \n";
    let save = json!({"action":"save", "body":prose});
    let get = json!({"action":"get"});
    let (a, b) = tokio::join!(one.run(save.clone()), two.run(save.clone()));
    let (ack, lost) = if let Ok(ack) = a { (ack, b) } else { (b.unwrap(), a) };
    conflict(lost);
    let revision = &ack["revision"];
    assert!(revision.is_string());
    assert!(ack.get("body").is_none());
    conflict(one.run(save).await);
    assert_eq!(
        two.run(get.clone()).await.unwrap(),
        json!({"id":two.id,"body":prose,"revision":revision})
    );

    let old_load = one.stage(get.clone()).await;
    let replace = json!({"action":"save", "revision":revision, "body":"replacement"});
    let ack = two.run(replace.clone()).await.unwrap();
    conflict(one.commit(old_load).await);
    conflict(one.run(replace).await);
    conflict(one.run(json!({"action":"delete", "revision":revision})).await);
    assert_eq!(
        one.run(get.clone()).await.unwrap(),
        json!({"id":one.id,"body":"replacement","revision":ack["revision"]})
    );
    let delete = json!({"action":"delete", "revision":ack["revision"]});
    assert_eq!(one.run(delete.clone()).await.unwrap(), json!({"id":one.id}));
    conflict(two.run(delete).await);
    assert_eq!(two.run(get).await.unwrap(), json!({"id":two.id}));
}

/// Reader release is not a permanent grant. A downgraded choice must roll
/// back a save, and a renewed session cannot release or erase a staged version.
#[tokio::test]
#[ignore = "integration: PostgreSQL"]
async fn a_read_choice_or_new_grant_cannot_finish_a_draft_request() {
    let pool = motet_testkit::services::database().await;
    crate::MIGRATOR.run(&pool).await.unwrap();
    let store = SessionStore::new(pool.clone(), [5; 32]);
    let one = Device::login(&pool, &store).await;
    let two = Device::login(&pool, &store).await;
    let save = json!({"action":"save", "body":"private text"});
    let create = one.stage(save.clone()).await;
    sqlx::query("UPDATE service.members_scene_continuations SET purpose = 'read' WHERE id = $1")
        .bind(one.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(one.commit(create).await, Err(XrpcError::NotFound));
    let ack = two.run(save).await.unwrap();
    let get = json!({"action":"get"});
    let load = two.stage(get.clone()).await;
    let delete = two.stage(json!({"action":"delete", "revision":ack["revision"]})).await;
    sqlx::query("UPDATE service.oauth_sessions SET generation = generation + 1 WHERE id = $1")
        .bind(two.session.as_bytes())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(two.commit(load).await, Err(XrpcError::NotFound));
    assert_eq!(two.commit(delete).await, Err(XrpcError::NotFound));
    assert_eq!(two.run(get).await.unwrap()["body"], "private text");
}
