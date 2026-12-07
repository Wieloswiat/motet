//! Independent integer-key histories protect durable dice's sealed-seed contract.

use std::collections::BTreeMap;

use motet_rules::dice::{
    Audience, Dice, Eligibility, Epoch, Failure, Inputs, Opportunity, Outcome, Phase, Publication, Refusal, Request,
    RequestKey, SlotKey, SlotState,
};
use motet_rules::{Cid, Did, OperationId, RecordUri, SceneId, StrongRef};
use proptest::prelude::*;

const SEED_BYTES: usize = 32;

fn reference(name: &str) -> StrongRef {
    StrongRef::new(RecordUri::new(format!("at://world/{name}")), Cid::new(name))
}

fn audience(private: bool) -> Audience {
    if private {
        Audience::Space {
            space: RecordUri::new("at:space/did:plc:world/at.motet.pilot.space.scene/scene"),
        }
    } else {
        Audience::Public
    }
}

fn slot(number: u8) -> SlotKey {
    SlotKey {
        world: Did::new("world"),
        action: RecordUri::new(format!("at://world/action/{number}")),
        actor: Did::new("author"),
        slot: "attack".into(),
    }
}

fn inputs(number: u8, private: bool) -> Inputs {
    Inputs {
        scene: SceneId::new("scene"),
        audience: audience(private),
        audience_generation: 4,
        action: Some(reference(&format!("action/{number}"))),
        expression: "2d6".into(),
        grammar: "motet-dice/1".into(),
        rules_version: "game/1".into(),
        sheet: None,
        algorithm_version: "motet-dice-chacha20/1".into(),
        limits_policy_version: "limits/1".into(),
    }
}

fn opportunity(number: u8, private: bool) -> Opportunity {
    Opportunity {
        reference: reference(&format!("opportunity/{number}")),
        slot: slot(number),
        epoch: Epoch(0),
        inputs: inputs(number, private),
    }
}

fn sealed_seed(tag: u8) -> Vec<u8> {
    if tag == 0 { Vec::new() } else { vec![tag; SEED_BYTES] }
}

fn request(number: u8, cid: u8, epoch: u32, seed_tag: u8, private: bool) -> Request {
    Request {
        world: Did::new("world"),
        key: RequestKey {
            audience: audience(private),
            author: Did::new("author"),
            collection: "roll.request".into(),
            rkey: number.to_string(),
        },
        cid: Cid::new(cid.to_string()),
        epoch: Epoch(epoch),
        opportunity: (number != 7).then(|| reference(&format!("opportunity/{}", number % 3))),
        inputs: inputs(number % 3, private),
        authority_revision: 9,
        result_uri: reference(&format!("result/{}", number % 5)).uri,
        sealed_seed: sealed_seed(seed_tag),
    }
}

fn publication(id: u8, value: u8) -> Publication {
    Publication {
        reference: StrongRef::new(
            reference(&format!("result/{}", id % 5)).uri,
            Cid::new(value.to_string()),
        ),
        signed_record: vec![value, 0, 255, value],
    }
}

fn fresh(private: bool) -> Dice {
    let mut dice = Dice::new(Did::new("world"), Epoch(0));
    for number in 0..3 {
        dice.open(opportunity(number, private))
            .expect("fresh slots have distinct actions and valid bound inputs");
    }
    dice
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Faces(Vec<u8>),
    Limit,
    Budget,
}

impl Answer {
    fn outcome(&self) -> Outcome {
        match self {
            Self::Faces(bytes) => Outcome::Rolled(bytes.clone()),
            Self::Limit => Outcome::Failed {
                code: Failure::LimitsExceeded,
                details: vec![9, 0, 9],
            },
            Self::Budget => Outcome::Failed {
                code: Failure::EntropyBudgetExhausted,
                details: vec![4, 2],
            },
        }
    }
}

#[derive(Clone, Debug)]
struct Accepted {
    cid: u8,
    epoch: u32,
    seed_tag: u8,
    answer: Option<Answer>,
    published: Option<u8>,
}

#[derive(Clone, Default)]
struct Facts {
    epoch: u32,
    accepted: BTreeMap<u8, Accepted>,
    aliases: BTreeMap<u8, u8>,
    winners: BTreeMap<u8, u8>,
    destinations: BTreeMap<u8, u8>,
    frozen: bool,
}

impl Facts {
    fn reserve(&mut self, id: u8, cid: u8, op: u8, epoch: u32, seed_tag: u8, authorized: bool) -> Result<(), Refusal> {
        if self.aliases.get(&op).is_some_and(|first| *first != id) {
            return Err(Refusal::Conflict);
        }
        if let Some(first) = self.accepted.get(&id) {
            if (first.cid, first.epoch, first.seed_tag) != (cid, epoch, seed_tag) {
                return Err(Refusal::Conflict);
            }
        } else {
            if seed_tag == 0 {
                return Err(Refusal::EmptySeed);
            }
            if !authorized {
                return Err(Refusal::Unauthorized);
            }
            if epoch != self.epoch {
                return Err(Refusal::RecoveryUnresolved);
            }
            if self.destinations.contains_key(&(id % 5)) {
                return Err(Refusal::Conflict);
            }
            if id != 7 {
                // All opportunities in this history predate recovery.
                if epoch != 0 {
                    return Err(Refusal::OpportunityMismatch);
                }
                if self.winners.contains_key(&(id % 3)) {
                    return Err(Refusal::SlotConsumed);
                }
                if self.frozen {
                    return Err(Refusal::RecoveryUnresolved);
                }
                self.winners.insert(id % 3, id);
            }
            self.destinations.insert(id % 5, id);
            self.accepted.insert(
                id,
                Accepted {
                    cid,
                    epoch,
                    seed_tag,
                    answer: None,
                    published: None,
                },
            );
        }
        self.aliases.insert(op, id);
        Ok(())
    }

    fn record(&mut self, id: u8, answer: Answer) -> Result<(), Refusal> {
        let first = self.accepted.get_mut(&id).ok_or(Refusal::Unknown)?;
        if let Some(previous) = &first.answer {
            return if previous == &answer {
                Ok(())
            } else {
                Err(Refusal::Conflict)
            };
        }
        first.answer = Some(answer);
        Ok(())
    }

    fn publish(&mut self, id: u8, value: u8) -> Result<(), Refusal> {
        let first = self.accepted.get_mut(&id).ok_or(Refusal::Unknown)?;
        if let Some(previous) = first.published {
            return if previous == value {
                Ok(())
            } else {
                Err(Refusal::Conflict)
            };
        }
        if first.answer.is_none() {
            return Err(Refusal::WrongPhase);
        }
        first.published = Some(value);
        Ok(())
    }

    fn recover(&mut self, epoch: u32) -> Result<(), Refusal> {
        if epoch <= self.epoch {
            return Err(Refusal::Conflict);
        }
        self.epoch = epoch;
        self.frozen = true;
        Ok(())
    }

    fn check(&self, dice: &Dice, private: bool) {
        assert_eq!(dice.epoch(), Epoch(self.epoch));
        for id in 0..8 {
            let key = request(id, 0, 0, 1, private).key;
            let actual = dice.receipt(&key);
            let Some(first) = self.accepted.get(&id) else {
                assert!(actual.is_none());
                continue;
            };
            let receipt = actual.expect("the model accepted this request");
            assert_eq!(
                receipt.request,
                request(id, first.cid, first.epoch, first.seed_tag, private)
            );
            assert_ne!(receipt.request.sealed_seed.as_slice(), b"".as_slice());
            let expected = first.answer.as_ref().map_or(Phase::Accepted, |answer| {
                first.published.map_or_else(
                    || Phase::Recorded(answer.outcome()),
                    |value| Phase::Published {
                        outcome: answer.outcome(),
                        publication: publication(id, value),
                    },
                )
            });
            assert_eq!(receipt.phase, expected);
        }
        for number in 0..3 {
            let expected = if let Some(&id) = self.winners.get(&number) {
                SlotState::Reserved(request(id, 0, 0, 1, private).key)
            } else if self.frozen {
                SlotState::RecoveryUnresolved
            } else {
                SlotState::Open
            };
            assert_eq!(dice.slot(&slot(number)), Some(&expected));
            let outcomes = (0u8..7)
                .filter(|id| *id % 3 == number)
                .filter_map(|id| dice.receipt(&request(id, 0, 0, 1, private).key))
                .filter(|receipt| matches!(receipt.phase, Phase::Recorded(_) | Phase::Published { .. }))
                .count();
            assert!(outcomes <= 1, "a restricted slot produced a second terminal outcome");
        }
    }
}

#[derive(Clone, Debug)]
enum Action {
    Reserve {
        id: u8,
        cid: u8,
        op: u8,
        old_epoch: bool,
        seed_tag: u8,
        authorized: bool,
    },
    Record {
        id: u8,
        answer: Answer,
    },
    Publish {
        id: u8,
        value: u8,
    },
    Recover {
        advance: bool,
    },
    Checkpoint,
    Restore,
}

fn actions() -> impl Strategy<Value = Vec<Action>> {
    let answer = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..32).prop_map(Answer::Faces),
        Just(Answer::Limit),
        Just(Answer::Budget),
    ];
    let action = prop_oneof![
        6 => (0u8..8, 0u8..3, 0u8..12, any::<bool>(), 0u8..4, any::<bool>()).prop_map(
            |(id, cid, op, old_epoch, seed_tag, authorized)| Action::Reserve {
                id,
                cid,
                op,
                old_epoch,
                seed_tag,
                authorized,
            }
        ),
        4 => (0u8..8, answer).prop_map(|(id, answer)| Action::Record { id, answer }),
        3 => (0u8..8, any::<u8>()).prop_map(|(id, value)| Action::Publish { id, value }),
        1 => any::<bool>().prop_map(|advance| Action::Recover { advance }),
        1 => Just(Action::Checkpoint),
        1 => Just(Action::Restore),
    ];
    proptest::collection::vec(action, 1..180)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Request/slot uniqueness, nonempty seed commitment and exact receipts survive
    /// adversarial histories, restarts and older checkpoint restores. Catches
    /// op-ID-only deduplication, empty or mutable seeds, failure releasing a slot,
    /// non-advancing recovery epochs, and older restores reopening `Open` slots.
    #[test]
    fn histories_never_reroll_burn_accepted_slots_or_replace_terminal_bytes(
        history in actions(),
        private in any::<bool>(),
    ) {
        let mut dice = fresh(private);
        let mut facts = Facts::default();
        let mut checkpoint = (dice.clone(), facts.clone());
        for action in history {
            match action {
                Action::Reserve { id, cid, op, old_epoch, seed_tag, authorized } => {
                    let epoch = if old_epoch { 0 } else { facts.epoch };
                    let expected = facts.reserve(id, cid, op, epoch, seed_tag, authorized);
                    let actual = dice
                        .reserve(
                            OperationId::new(op.to_string()),
                            request(id, cid, epoch, seed_tag, private),
                            if authorized { Eligibility::Eligible } else { Eligibility::Unauthorized },
                        )
                        .map(|_| ());
                    prop_assert_eq!(actual, expected);
                }
                Action::Record { id, answer } => {
                    prop_assert_eq!(
                        dice.record(&request(id, 0, 0, 1, private).key, answer.outcome()),
                        facts.record(id, answer),
                    );
                }
                Action::Publish { id, value } => {
                    prop_assert_eq!(
                        dice.publish(&request(id, 0, 0, 1, private).key, publication(id, value)),
                        facts.publish(id, value),
                    );
                }
                Action::Recover { advance } => {
                    let target = if advance { facts.epoch + 1 } else { facts.epoch };
                    prop_assert_eq!(dice.recover(Epoch(target)), facts.recover(target));
                }
                Action::Checkpoint => checkpoint = (dice.clone(), facts.clone()),
                Action::Restore => {
                    let epoch = facts.epoch + 1;
                    (dice, facts) = checkpoint.clone();
                    prop_assert_eq!(dice.recover(Epoch(epoch)), facts.recover(epoch));
                }
            }
            facts.check(&dice, private);
        }
        // The shard stores JSON; compound map keys must not panic its snapshot path.
        let encoded = serde_json::to_vec(&dice).unwrap();
        let restored: Dice = serde_json::from_slice(&encoded).unwrap();
        prop_assert_eq!(restored, dice);
    }

    /// Empty `sealed_seed` is refused before consuming a slot, recording an operation
    /// alias or mutating state. Catches accepting an unseeded request that cannot replay.
    #[test]
    fn empty_sealed_seed_is_refused_without_consuming_slot(
        private in any::<bool>(),
        id in 0u8..8,
        authorized in any::<bool>(),
    ) {
        let mut dice = fresh(private);
        let before = dice.clone();
        let empty = request(id, 0, 0, 0, private);
        let actual = dice.reserve(
            OperationId::new("attempt"),
            empty,
            if authorized { Eligibility::Eligible } else { Eligibility::Unauthorized },
        );
        prop_assert_eq!(actual, Err(Refusal::EmptySeed));
        prop_assert_eq!(dice, before);
    }

    /// Crash or older-checkpoint restore while a request is `Accepted` preserves its
    /// `sealed_seed` and reserved slot so deterministic replay records the exact same
    /// roll as an uninterrupted server. Catches burning `Accepted` slots on restart
    /// or freezing already-reserved seeded requests during `recover`.
    #[test]
    fn restart_and_recovery_in_accepted_finish_deterministically_without_burning_slots(
        private in any::<bool>(),
        seed in proptest::collection::vec(any::<u8>(), 1..=64),
        pub_byte in any::<u8>(),
    ) {
        let evaluate_from_receipt = |dice: &Dice, key: &RequestKey| -> Outcome {
            let receipt = dice.receipt(key).expect("accepted receipt retained");
            let mut encoded = receipt.request.sealed_seed.clone();
            encoded.extend_from_slice(receipt.request.inputs.expression.as_bytes());
            encoded.extend_from_slice(receipt.request.inputs.algorithm_version.as_bytes());
            Outcome::Rolled(encoded)
        };

        let mut live = fresh(private);
        let mut req = request(0, 0, 0, 1, private);
        req.sealed_seed = seed;
        live.reserve(OperationId::new("accept"), req.clone(), Eligibility::Eligible).unwrap();

        // Simulate both an in-epoch process restart (JSON snapshot) and an older export restore.
        let snapshot_bytes = serde_json::to_vec(&live).unwrap();
        let mut restarted: Dice = serde_json::from_slice(&snapshot_bytes).unwrap();
        let mut recovered_export = live.clone();

        // Live node finishes before crash.
        let live_outcome = evaluate_from_receipt(&live, &req.key);
        live.record(&req.key, live_outcome).unwrap();
        live.publish(&req.key, publication(0, pub_byte)).unwrap();

        // Restarted node resumes from `Accepted` and produces identical bytes.
        let restart_outcome = evaluate_from_receipt(&restarted, &req.key);
        restarted.record(&req.key, restart_outcome).unwrap();
        restarted.publish(&req.key, publication(0, pub_byte)).unwrap();
        prop_assert_eq!(restarted.receipt(&req.key), live.receipt(&req.key));

        // Older export restored in Epoch(1): Open slots freeze, but Accepted request 0 finishes identically.
        recovered_export.recover(Epoch(1)).unwrap();
        prop_assert_eq!(recovered_export.slot(&slot(0)), Some(&SlotState::Reserved(req.key.clone())));
        prop_assert_eq!(recovered_export.slot(&slot(1)), Some(&SlotState::RecoveryUnresolved));
        prop_assert_eq!(recovered_export.slot(&slot(2)), Some(&SlotState::RecoveryUnresolved));
        let export_outcome = evaluate_from_receipt(&recovered_export, &req.key);
        recovered_export.record(&req.key, export_outcome).unwrap();
        recovered_export.publish(&req.key, publication(0, pub_byte)).unwrap();
        prop_assert_eq!(recovered_export.receipt(&req.key), live.receipt(&req.key));
    }

    /// First terminal bytes win across arbitrary retries and recovery. Catches
    /// a later evaluator or publication attempt overwriting an unpublished roll.
    #[test]
    fn terminal_receipts_are_immutable(bytes in proptest::collection::vec(any::<u8>(), 0..256), other in any::<u8>()) {
        let mut dice = fresh(false);
        let req = request(0, 0, 0, 1, false);
        dice.reserve(OperationId::new("first"), req.clone(), Eligibility::Eligible).unwrap();
        let outcome = Outcome::Rolled(bytes.clone());
        dice.record(&req.key, outcome.clone()).unwrap();
        let first = dice.receipt(&req.key).unwrap().clone();

        let conflicting = Outcome::Rolled(if bytes == vec![other] { vec![other.wrapping_add(1)] } else { vec![other] });
        prop_assert_eq!(dice.record(&req.key, conflicting), Err(Refusal::Conflict));
        prop_assert_eq!(dice.record(&req.key, outcome), Ok(()));
        prop_assert_eq!(dice.receipt(&req.key), Some(&first));
        prop_assert_eq!(dice.reserve(OperationId::new("fresh-op"), req.clone(), Eligibility::Unauthorized), Ok(&first));

        dice.publish(&req.key, publication(0, other)).unwrap();
        let published = dice.receipt(&req.key).unwrap().clone();
        prop_assert_eq!(dice.publish(&req.key, publication(0, other.wrapping_add(1))), Err(Refusal::Conflict));
        prop_assert_eq!(dice.publish(&req.key, publication(0, other)), Ok(()));
        prop_assert_eq!(dice.receipt(&req.key), Some(&published));

        dice.recover(Epoch(1)).unwrap();
        prop_assert_eq!(dice.receipt(&req.key), Some(&published));
        prop_assert_eq!(dice.reserve(OperationId::new("third-op"), req, Eligibility::Eligible), Ok(&published));
    }

    /// Restoring an apparently open opportunity cannot erase an unseen outcome,
    /// and recovery refuses non-advancing epochs. Catches epoch-in-slot keys,
    /// non-monotonic recovery epochs, and treating a missing old request as free-form.
    #[test]
    fn older_checkpoint_freezes_open_slots_and_missing_requests(private in any::<bool>(), id in 0u8..7) {
        let mut live = fresh(private);
        let mut old = live.clone();
        let req = request(id, 0, 0, 1, private);
        live.reserve(OperationId::new("lost"), req.clone(), Eligibility::Eligible).unwrap();
        live.record(&req.key, Outcome::Rolled(vec![6])).unwrap();

        prop_assert_eq!(old.recover(Epoch(0)), Err(Refusal::Conflict));
        old.recover(Epoch(1)).unwrap();
        prop_assert_eq!(old.recover(Epoch(1)), Err(Refusal::Conflict));
        prop_assert_eq!(old.reserve(OperationId::new("retry"), req, Eligibility::Eligible), Err(Refusal::RecoveryUnresolved));

        let mut recreated = opportunity(id % 3, private);
        recreated.epoch = Epoch(1);
        recreated.reference = reference("new-opportunity");
        prop_assert_eq!(old.open(recreated), Err(Refusal::Conflict));

        let free = request(7, 0, 0, 1, private);
        prop_assert_eq!(old.reserve(OperationId::new("free"), free, Eligibility::Eligible), Err(Refusal::RecoveryUnresolved));
    }

    /// Every deterministic evaluation failure consumes the restricted slot.
    /// Catches cleanup that releases a slot after failed evaluation.
    #[test]
    fn failures_permanently_consume_the_winning_slot(code in 0u8..5, private in any::<bool>()) {
        let failure = match code {
            0 => Failure::InvalidNotation,
            1 => Failure::Unsupported,
            2 => Failure::LimitsExceeded,
            3 => Failure::ArithmeticOverflow,
            _ => Failure::EntropyBudgetExhausted,
        };
        let mut dice = fresh(private);
        let winner = request(0, 0, 0, 1, private);
        dice.reserve(OperationId::new("winner"), winner.clone(), Eligibility::Eligible).unwrap();
        let outcome = Outcome::Failed { code: failure, details: vec![0, 255, code] };
        dice.record(&winner.key, outcome).unwrap();
        let first = dice.receipt(&winner.key).unwrap().clone();
        prop_assert_eq!(dice.reserve(OperationId::new("retry"), winner.clone(), Eligibility::Eligible), Ok(&first));
        prop_assert_eq!(
            dice.reserve(OperationId::new("competitor"), request(3, 1, 0, 2, private), Eligibility::Eligible),
            Err(Refusal::SlotConsumed),
        );
        prop_assert_eq!(dice.record(&winner.key, Outcome::Rolled(vec![1])), Err(Refusal::Conflict));
    }

    /// Stable identity includes audience, author, collection and rkey. Catches
    /// accidental global deduplication by rkey or omission of Space identity.
    #[test]
    fn all_request_identity_dimensions_are_distinct(dimension in 0u8..5) {
        let mut dice = fresh(false);
        let first = request(7, 0, 0, 1, false);
        let mut other = first.clone();
        match dimension {
            0 => other.key.audience = audience(true),
            1 => other.key.author = Did::new("another"),
            2 => other.key.collection = "another.request".into(),
            3 => other.key.rkey = "another".into(),
            _ => other.key.audience = Audience::Space { space: RecordUri::new("at:space/did:plc:world/at.motet.pilot.space.scene/other") },
        }
        other.inputs.audience = other.key.audience.clone();
        other.result_uri = reference("result/other").uri;
        other.sealed_seed = sealed_seed(2);
        dice.reserve(OperationId::new("first"), first.clone(), Eligibility::Eligible).unwrap();
        dice.reserve(OperationId::new("other"), other.clone(), Eligibility::Eligible).unwrap();
        dice.record(&first.key, Outcome::Rolled(vec![1])).unwrap();
        dice.record(&other.key, Outcome::Rolled(vec![2])).unwrap();
        prop_assert_eq!(&dice.receipt(&first.key).unwrap().phase, &Phase::Recorded(Outcome::Rolled(vec![1])));
        prop_assert_eq!(&dice.receipt(&other.key).unwrap().phase, &Phase::Recorded(Outcome::Rolled(vec![2])));
    }

    /// One destination cannot represent two requests, while separate Spaces may
    /// reuse an `AT-URI`. Catches result overwrites and URI-only private deduplication.
    #[test]
    fn destinations_are_unique_within_their_audience(separate_space in any::<bool>()) {
        let mut dice = fresh(false);
        let first = request(7, 0, 0, 1, false);
        let mut other = request(6, 0, 0, 2, false);
        other.opportunity = None;
        other.result_uri = first.result_uri.clone();
        if separate_space {
            other.key.audience = audience(true);
            other.inputs.audience = audience(true);
        }
        dice.reserve(OperationId::new("first"), first, Eligibility::Eligible).unwrap();
        let before = dice.clone();
        let actual = dice.reserve(OperationId::new("other"), other, Eligibility::Eligible).map(|_| ());
        if separate_space {
            prop_assert_eq!(actual, Ok(()));
        } else {
            prop_assert_eq!(actual, Err(Refusal::Conflict));
            prop_assert_eq!(dice, before);
        }
    }

    /// Publication requires a recorded outcome and matches the captured URI while
    /// accepting the signed result CID. Catches publishing from `Accepted` or to another URI.
    #[test]
    fn publication_matches_the_frozen_uri_and_requires_recorded_outcome(part in 0u8..3, value in any::<u8>()) {
        let mut dice = fresh(false);
        let req = request(0, 0, 0, 1, false);
        dice.reserve(OperationId::new("first"), req.clone(), Eligibility::Eligible).unwrap();
        prop_assert_eq!(dice.publish(&req.key, publication(0, value)), Err(Refusal::WrongPhase));

        dice.record(&req.key, Outcome::Rolled(vec![value])).unwrap();
        let before = dice.clone();
        let mut wrong = publication(0, value);
        wrong.reference.uri = RecordUri::new(match part {
            0 => "at://another/result/0",
            1 => "at://world/another/0",
            _ => "at://world/result/another",
        });
        prop_assert_eq!(dice.publish(&req.key, wrong), Err(Refusal::Conflict));
        prop_assert_eq!(&dice, &before);
        let mut valid = publication(0, value);
        valid.reference.cid = Cid::new("the-signed-result-cid");
        dice.publish(&req.key, valid.clone()).unwrap();
        prop_assert!(
            matches!(&dice.receipt(&req.key).unwrap().phase, Phase::Published { publication, .. } if publication == &valid),
            "the pinned URI accepts the signed result CID"
        );
    }

    /// Recovery freezes old `Open` actions, not legitimate new play. Catches using a
    /// global recovery lock that also prevents a GM opening a new action.
    #[test]
    fn new_epoch_actions_can_roll_while_old_open_slots_remain_frozen(private in any::<bool>()) {
        let mut dice = fresh(private);
        dice.recover(Epoch(1)).unwrap();
        let mut new_opportunity = opportunity(3, private);
        new_opportunity.epoch = Epoch(1);
        dice.open(new_opportunity.clone()).unwrap();
        let mut req = request(6, 0, 1, 1, private);
        req.opportunity = Some(new_opportunity.reference);
        req.inputs = new_opportunity.inputs;
        dice.reserve(OperationId::new("new-action"), req.clone(), Eligibility::Eligible).unwrap();
        dice.record(&req.key, Outcome::Rolled(vec![6])).unwrap();
        dice.publish(&req.key, publication(6, 77)).unwrap();
        prop_assert!(matches!(dice.receipt(&req.key).unwrap().phase, Phase::Published { .. }), "new actions remain publishable after recovery");
        prop_assert_eq!(dice.slot(&slot(0)), Some(&SlotState::RecoveryUnresolved));
        prop_assert_eq!(dice.reserve(OperationId::new("old-action"), request(0, 0, 0, 1, private), Eligibility::Eligible), Err(Refusal::RecoveryUnresolved));
    }

    /// Changing any pinned context or `sealed_seed` on retry conflicts without
    /// mutation. Catches accepting a fresh seed or altered inputs for an existing request.
    #[test]
    fn changed_bound_inputs_or_seed_conflict_without_mutation(field in 0u8..15, private in any::<bool>()) {
        let mut dice = fresh(private);
        let req = request(0, 0, 0, 1, private);
        dice.reserve(OperationId::new("first"), req.clone(), Eligibility::Eligible).unwrap();
        let before = dice.clone();
        let mut changed = req;
        match field {
            0 => changed.cid = Cid::new("different"),
            1 => changed.epoch = Epoch(1),
            2 => changed.inputs.expression = "3d6".into(),
            3 => changed.inputs.grammar = "other".into(),
            4 => changed.inputs.rules_version = "other".into(),
            5 => changed.inputs.sheet = Some(reference("sheet")),
            6 => changed.inputs.algorithm_version = "other".into(),
            7 => changed.inputs.limits_policy_version = "other".into(),
            8 => changed.inputs.audience_generation += 1,
            9 => changed.inputs.scene = SceneId::new("other"),
            10 => changed.opportunity = Some(reference("other")),
            11 => changed.world = Did::new("other"),
            12 => changed.result_uri = reference("result/other").uri,
            13 => changed.sealed_seed = sealed_seed(2),
            _ => changed.sealed_seed = Vec::new(),
        }
        prop_assert_eq!(dice.reserve(OperationId::new("retry"), changed, Eligibility::Eligible), Err(Refusal::Conflict));
        prop_assert_eq!(dice, before);
    }
}

/// Dangling slot reservations in a corrupted export freeze during `recover`
/// instead of remaining spuriously `Reserved` without a backing seeded receipt.
/// Catches `recover` trusting `SlotState::Reserved` without verifying its receipt.
#[test]
fn recover_freezes_inconsistent_reserved_slot_without_seeded_receipt() {
    let mut dice = fresh(false);
    let req = request(0, 0, 0, 1, false);
    dice.reserve(OperationId::new("first"), req, Eligibility::Eligible)
        .unwrap();

    let mut raw: serde_json::Value = serde_json::to_value(&dice).unwrap();
    raw["requests"].as_array_mut().unwrap().clear();
    let mut inconsistent: Dice = serde_json::from_value(raw).unwrap();

    inconsistent.recover(Epoch(1)).unwrap();
    assert_eq!(inconsistent.slot(&slot(0)), Some(&SlotState::RecoveryUnresolved));
}
