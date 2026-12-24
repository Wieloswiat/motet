use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use motet_rules::OperationId;
use motet_rules::world::Command;
use object_store::memory::InMemory;
use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::keys::{MasterKey, Purpose};
use crate::shard::{self, Options, Shard};
use crate::spaces::{ProfileInput, SpaceWrite};

fn queue() -> Queue {
    Queue::new("unchanged".into())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// A sparse cast can skip a player or repeat the first after wraparound.
    /// A revision derived only from the player, CID or clock would repeat too.
    #[test]
    fn one_turn_per_eligible_player_per_lap_even_with_a_stationary_clock(
        present in prop::collection::vec(any::<bool>(), 1..=100),
    ) {
        let world = Did::new("did:plc:world");
        let scene = SceneId::new("scene");
        let now = DateTime::UNIX_EPOCH;
        let mut queue = queue();
        let cast: Vec<_> = (0..present.len()).rev().map(|n| Did::new(format!("did:plc:p{n}"))).collect();
        let ready: Vec<_> = cast.iter().zip(present).filter_map(|(id, here)| here.then_some(id)).collect();
        queue.reconcile(&cast, &ready, 3, now).unwrap();
        let mut revisions = BTreeSet::new();
        for player in ready.iter().cycle().take(2 * ready.len()) {
            prop_assert_eq!(queue.current(), Some(*player));
            prop_assert!(revisions.insert(queue.revision(&world, &scene).unwrap()));
            queue.pass(&cast, &ready, 3, now).unwrap();
        }
        prop_assert_eq!(queue.current(), ready.first().copied());
        prop_assert!(revisions.insert(queue.revision(&world, &scene).unwrap()));
    }
}

/// Reading after the deadline must neither force a pass nor reset the clock.
/// Even after a pause, a returning player gets a full window, not the old one.
#[test]
fn a_late_turn_stays_put_until_eligibility_changes() {
    let cast = [Did::new("did:plc:alice"), Did::new("did:plc:bob")];
    let now = DateTime::UNIX_EPOCH;
    let later = now + Days::new(15);
    let mut queue = queue();
    queue.reconcile(&cast, &[&cast[1]], 14, now).unwrap();
    queue.reconcile(&cast, &[&cast[0], &cast[1]], 14, later).unwrap();
    assert_eq!(queue.current(), Some(&cast[1]));
    assert_eq!(queue.turn.as_ref().unwrap().due_at, "1970-01-15T00:00:00.000Z");
    queue.reconcile(&cast, &[], 14, later).unwrap();
    assert!(queue.turn.is_none());
    queue.reconcile(&cast, &[&cast[1]], 14, later).unwrap();
    assert_eq!(queue.current(), Some(&cast[1]));
    assert_eq!(queue.turn.unwrap().due_at, "1970-01-30T00:00:00.000Z");
}

struct SimultaneousReturn;

impl Op for SimultaneousReturn {
    type Output = (Queue, Queue);
    type Error = SpaceError;

    async fn run(self, txn: &mut Txn<'_>) -> Result<Self::Output, SpaceError> {
        let world = Did::new("did:web:world.example");
        let owner = Did::new("did:web:owner.example");
        let gm = Did::new("did:web:gm.example");
        txn.begin_world(world.clone(), 1).unwrap();
        txn.generate_key(&world, Purpose::Signing).unwrap();
        txn.generate_key(&world, Purpose::Kem).unwrap();
        crate::repo::genesis(txn, &world).await?;
        spaces::bootstrap(txn, &world, &owner, ProfileInput::default()).await?;
        let members = spaces::world_space(&world, spaces::MEMBERS)?;
        let membership = json!({"member":gm, "roles":[spaces::GM_ROLE], "createdAt":"1970-01-01T00:00:00Z"});
        let write = SpaceWrite::create("group.opensocial.membership", gm.as_str(), &membership)?;
        spaces::write_as_world(txn, &members, vec![write]).await?;

        let scene = SceneId::new("crossing");
        let record = Schedule {
            cast: vec![owner, gm],
            state: "open".into(),
            turn_days: Some(3),
        };
        let open = Command::OpenScene {
            scene: scene.clone(),
            cast: record.cast.iter().cloned().collect(),
        };
        txn.command(world.clone(), OperationId::new("open"), open)
            .await
            .unwrap()
            .unwrap();
        let end = DateTime::UNIX_EPOCH + Days::new(1);
        for member in &record.cast {
            let key = keys::away(&world, member.as_str());
            let entry = json!({"did":member, "until":end.to_rfc3339()});
            let sealed = txn.seal_application(&key, &spaces::encode(&entry)?)?;
            txn.put(key, sealed.into());
        }
        let key = keys::scene_turn(&world, scene.as_str());
        let before = end - chrono::TimeDelta::nanoseconds(1);
        update(txn, &world, &scene, "unchanged", &record, before).await?;
        let paused = Queue::load(&txn.get(&key).await?.unwrap(), "unchanged")?;
        update(txn, &world, &scene, "unchanged", &record, end).await?;
        let resumed = Queue::load(&txn.get(&key).await?.unwrap(), "unchanged")?;
        Ok((paused, resumed))
    }
}

/// Sampling the wall clock while reading each entry could split a shared
/// return instant, skipping the first player or shortening the new turn.
#[tokio::test]
async fn simultaneous_returns_resume_in_cast_order_at_the_decision_time() {
    let master = Arc::new(MasterKey::from_bytes(&[42; 32]));
    let shard = Shard::open(Arc::new(InMemory::new()), "turns", master).await.unwrap();
    let options = Options {
        max_batch: 1,
        checkpoint_every: Duration::from_secs(3600),
    };
    let handle = shard::spawn(shard, options);
    let (paused, resumed) = handle.run(SimultaneousReturn).await.unwrap().unwrap();
    assert!(paused.turn.is_none());
    let turn = resumed.turn.unwrap();
    assert_eq!(turn.player.as_str(), "did:web:owner.example");
    assert_eq!(turn.due_at, "1970-01-05T00:00:00.000Z");
}

/// A newly added player must not jump the queue on the same edit that
/// removes the current player, even if the successor is across the wrap.
#[test]
fn a_cast_edit_keeps_the_next_survivors_place() {
    let [a, b, c, d] = ["a", "b", "c", "d"].map(Did::new);
    let old = [a, b, c];
    let mut queue = queue();
    queue.select(Some(&old[2]), 7, DateTime::UNIX_EPOCH).unwrap();
    queue.reconcile(&old, &[&d, &old[1]], 7, DateTime::UNIX_EPOCH).unwrap();
    assert_eq!(queue.current(), Some(&old[1]));
}

/// A client using the wrong action must not accidentally pass or spend its
/// operation as a read when the body includes fields from a different action.
#[test]
fn mismatched_action_fields_are_not_ignored() {
    for (action, extra) in [("status", "op"), ("status", "actor"), ("pass", "target")] {
        let mut body = serde_json::json!({"world":"did:plc:world","scene":"key","action":action});
        if action == "pass" {
            body["op"] = "advance".into();
            body["revision"] = "current".into();
            body["swapRecord"] = "cid".into();
        }
        body[extra] = "did:plc:bob".into();
        assert!(serde_json::from_value::<Input>(body).is_err());
    }
}
