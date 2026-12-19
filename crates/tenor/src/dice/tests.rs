//! Drive the real shard and PDS reader. Only the issuer and public PDS are fixtures.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use atproto_identity::model::Document;
use atproto_identity::traits::IdentityResolver;
use axum::{Json, Router, routing::get};
use motet_net::{Fetcher, Policy};
use motet_rules::Cid;
use motet_rules::dice::Receipt;
use motet_rules::world::Command;
use object_store::ObjectStore;
use object_store::memory::InMemory;
use serde_json::json;

use super::*;
use crate::keys::{MasterKey, Purpose};
use crate::shard::{self, Entry, Options, Shard};
use crate::spaces::{self, ProfileInput};
use crate::world::{START_CLOSING, StartClosing, Status, WorldInfo};

const WORLD: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
const OWNER: &str = "did:web:owner.example";
const CREATED: &str = "2026-10-26T00:00:00Z";
const MASTER: [u8; 32] = [52; 32];

struct Setup;

impl Op for Setup {
    type Output = ();
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<(), SpaceError> {
        let world = Did::new(WORLD);
        let owner = Did::new(OWNER);
        txn.begin_world(world.clone(), 1).unwrap();
        txn.generate_key(&world, Purpose::Signing).unwrap();
        txn.generate_key(&world, Purpose::Kem).unwrap();
        let info = WorldInfo {
            did: world.clone(),
            owner: owner.clone(),
            handle: "dice.motet.test".into(),
            epoch: 1,
            status: Status::Active,
            created: CREATED.into(),
            document: serde_json::from_value(json!({"id": WORLD})).unwrap(),
        };
        txn.put(keys::world_info(&world), serde_json::to_vec(&info)?.into());
        repo::genesis(txn, &world).await?;
        spaces::bootstrap(txn, &world, &owner, ProfileInput::default()).await?;
        let record = json!({"$type": Scene::NSID, "title":"The Approach", "state":"open",
            "cast":[OWNER], "openedBy":OWNER, "createdAt":CREATED});
        repo::commit(
            txn,
            &world,
            vec![repo::Write::Create {
                collection: Scene::NSID.parse()?,
                rkey: "scene".into(),
                record: repo::record_from_json(&record)?,
            }],
            None,
        )
        .await?;
        txn.command(
            world,
            OperationId::new("open"),
            Command::OpenScene {
                scene: SceneId::new("scene"),
                cast: BTreeSet::from([owner]),
            },
        )
        .await
        .unwrap()
        .unwrap();
        Ok(())
    }
}

async fn open(store: &Arc<dyn ObjectStore>) -> Handle {
    let shard = Shard::open(Arc::clone(store), "dice", Arc::new(MasterKey::from_bytes(&MASTER)))
        .await
        .unwrap();
    shard::spawn(
        shard,
        Options {
            max_batch: 8,
            checkpoint_every: Duration::from_secs(3600),
        },
    )
}

async fn fixture() -> (Arc<dyn ObjectStore>, Handle) {
    let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
    let shard = open(&store).await;
    shard.run(Setup).await.unwrap().unwrap();
    (store, shard)
}

fn caller(jti: &str, method: &str) -> Caller {
    Caller::Service {
        did: OWNER.into(),
        lxm: method.into(),
        audience: WORLD.into(),
        jti: Some(jti.into()),
        expires_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 60,
    }
}

fn record(expression: &str) -> Value {
    json!({"$type": RollRequest::NSID, "world": WORLD, "scene": "scene", "createdAt": CREATED,
           "expression": expression, "epoch": 1, "audience": "public"})
}

fn pinned(value: &Value, id: u64) -> (StrongRef, Value) {
    let rkey = Tid::from_parts(1_700_000_000_000_000 + id, 0);
    let uri = format!("at://{OWNER}/{}/{rkey}", RollRequest::NSID);
    let cid = compute_cid(&repo::record_from_json(value).unwrap()).to_string();
    let response = json!({"uri": uri, "cid": cid, "value": value});
    (StrongRef::new(RecordUri::new(uri), Cid::new(cid)), response)
}

struct Directory(Option<String>);

#[async_trait::async_trait]
impl IdentityResolver for Directory {
    async fn resolve(&self, did: &str) -> anyhow::Result<Document> {
        let endpoint = self.0.as_ref().ok_or_else(|| anyhow::anyhow!("author offline"))?;
        Ok(serde_json::from_value(
            json!({"id": did, "service": [{"id": "#atproto_pds",
            "type": "AtprotoPersonalDataServer", "serviceEndpoint": endpoint}]}),
        )?)
    }
}

fn pds(endpoint: Option<String>) -> Pds {
    Pds::new(
        Fetcher::new(Policy::default().allow_private()).unwrap(),
        Arc::new(Directory(endpoint)),
    )
}

async fn submit(shard: &Handle, pds: &Pds, token: &str, op: &str, pin: &StrongRef) -> Result<(), RequestError> {
    record_public(
        shard,
        pds,
        caller(token, REQUEST_PUBLIC),
        Did::new(WORLD),
        OperationId::new(op),
        pin.clone(),
    )
    .await
}

fn attempt(pin: StrongRef) -> Attempt {
    Attempt::new(
        caller("first", REQUEST_PUBLIC),
        Did::new(WORLD),
        OperationId::new("op"),
        pin,
    )
    .unwrap()
}

async fn receipt(shard: &Handle, key: &RequestKey) -> Receipt {
    let raw = shard
        .reader()
        .get(&keys::public_roll(&Did::new(WORLD), &key.author, &key.rkey))
        .await
        .unwrap()
        .unwrap();
    let dice: Dice = serde_json::from_slice(&raw).unwrap();
    dice.receipt(key).unwrap().clone()
}

/// Losing the server after acceptance must not allow fresh entropy, even when
/// two fresh tokens resume the request and its PDS is now unreachable.
#[tokio::test]
async fn restart_and_racing_retries_record_only_the_committed_seed() {
    let (store, shard) = fixture().await;
    let (pin, body) = pinned(&record("8D20kh3 + 2"), 1);
    let attempt = attempt(pin.clone());
    let key = attempt.key.clone();
    let read = Some(attempt.verify(&serde_json::to_vec(&body).unwrap()));
    let next = shard.run(Reserve { attempt, read }).await.unwrap().unwrap();
    assert!(matches!(next, Next::Evaluate(_)));
    let accepted = receipt(&shard, &key).await;
    assert_eq!(accepted.phase, Phase::Accepted);
    drop(shard);
    let shard = open(&store).await;
    let offline = pds(None);
    assert!(matches!(
        submit(&shard, &offline, "first", "op", &pin).await,
        Err(RequestError::Space(SpaceError::NotAuthorized))
    ));
    let (same, alias) = tokio::join!(
        submit(&shard, &offline, "a", "op", &pin),
        submit(&shard, &offline, "b", "alias", &pin)
    );
    same.unwrap();
    alias.unwrap();
    let recorded = receipt(&shard, &key).await;
    assert_eq!(accepted.request, recorded.request);
    let seed = MasterKey::from_bytes(&MASTER)
        .unseal_dice_seed(&Did::new(WORLD), &key, &accepted.request.sealed_seed)
        .unwrap();
    let roll = parse("8d20kh3+2")
        .unwrap()
        .roll(&mut motet_dice::SeededSource::new(seed), Limits::default())
        .unwrap();
    assert_eq!(
        recorded.phase,
        Phase::Recorded(Outcome::Rolled(serde_json::to_vec(&roll).unwrap()))
    );
    drop(shard);
    let shard = open(&store).await;
    let (new_pin, _) = pinned(&record("1d4"), 2);
    let (edit, _) = pinned(&record("1d4"), 1);
    for (op, other) in [("alias", new_pin), ("other", edit)] {
        assert!(matches!(
            submit(&shard, &offline, "c", op, &other).await,
            Err(RequestError::Refused(Refusal::Conflict))
        ));
    }
    submit(&shard, &offline, "c", "op", &pin).await.unwrap();
    assert_eq!(receipt(&shard, &key).await, recorded);
}

/// A PDS can return edited content under the original CID. Neither those
/// bytes nor requests scoped to a Space or an opportunity are free-form rolls.
#[test]
fn only_the_exact_explicitly_public_record_can_authorize_a_roll() {
    let (pin, mut response) = pinned(&record("1d6"), 3);
    response["value"]["expression"] = json!("1d20");
    assert!(matches!(
        attempt(pin).verify(&serde_json::to_vec(&response).unwrap()),
        Err(RequestError::Unconfirmed)
    ));
    for (field, value) in [
        ("audience", json!("space")),
        ("epoch", Value::Null),
        ("action", json!("restricted")),
        ("opportunity", json!({"uri": response["uri"], "cid": response["cid"]})),
    ] {
        let mut invalid = record("d20");
        invalid[field] = value;
        let (pin, body) = pinned(&invalid, 3);
        assert!(
            matches!(
                attempt(pin).verify(&serde_json::to_vec(&body).unwrap()),
                Err(RequestError::Invalid)
            ),
            "{field}"
        );
    }
}

async fn change(shard: &Handle, op: &str, command: Command) {
    shard
        .submit(Entry::Apply {
            world: Did::new(WORLD),
            op: OperationId::new(op),
            command,
        })
        .await
        .unwrap()
        .unwrap();
}

/// During PDS read-back a GM can remove or suspend a member. Checking only
/// before network I/O would reserve the seed and spend the member token.
#[tokio::test]
async fn cast_and_sanctions_are_checked_at_reservation_not_at_fetch() {
    let (_, shard) = fixture().await;
    let (pin, response) = pinned(&record(&["d6"; 65].join("+")), 4);
    let key = attempt(pin.clone()).key;
    let owner = Did::new(OWNER);
    let scene = SceneId::new("scene");
    let app = Router::new().route(
        "/xrpc/com.atproto.repo.getRecord",
        get({
            let handle = shard.clone();
            move || async move {
                // Exact command replay leaves any later cast updates in place.
                change(
                    &handle,
                    "during-fetch",
                    Command::LeaveCast {
                        scene: SceneId::new("scene"),
                        member: Did::new(OWNER),
                    },
                )
                .await;
                Json(response)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let author = pds(Some(format!("http://{}", listener.local_addr().unwrap())));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let request = || submit(&shard, &author, "single-token", "op", &pin);
    assert!(matches!(
        request().await,
        Err(RequestError::Refused(Refusal::Unauthorized))
    ));
    change(
        &shard,
        "return",
        Command::JoinCast {
            scene,
            member: owner.clone(),
        },
    )
    .await;
    change(&shard, "ban", Command::Suspend { member: owner.clone() }).await;
    assert!(matches!(
        request().await,
        Err(RequestError::Refused(Refusal::Unauthorized))
    ));
    change(&shard, "clear", Command::Reinstate { member: owner }).await;
    request().await.unwrap();
    server.abort();
    let recorded = receipt(&shard, &key).await;
    assert!(matches!(
        recorded.phase,
        Phase::Recorded(Outcome::Failed {
            code: Failure::LimitsExceeded,
            ..
        })
    ));
    assert!(matches!(
        request().await,
        Err(RequestError::Space(SpaceError::NotAuthorized))
    ));
}

/// A successful read-back that crosses the World cutoff may not reserve a
/// public result. This catches treating Closing as still public.
#[tokio::test]
async fn a_request_fetched_before_cutoff_cannot_cross_the_public_write_barrier() {
    let (_, shard) = fixture().await;
    let (pin, body) = pinned(&record("d6"), 5);
    let attempt = attempt(pin);
    let read = Some(attempt.verify(&serde_json::to_vec(&body).unwrap()));
    let closing = StartClosing::new(caller("owner", START_CLOSING), Did::new(WORLD), "closing".into(), 0).unwrap();
    shard.run(closing).await.unwrap().unwrap();
    assert!(matches!(
        shard.run(Reserve { attempt, read }).await.unwrap(),
        Err(RequestError::Refused(Refusal::Unauthorized))
    ));
    assert!(
        shard
            .reader()
            .get(&keys::service_token(&Did::new(OWNER), "first"))
            .await
            .unwrap()
            .is_none()
    );
}
