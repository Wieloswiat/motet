//! Sealed World keys and dice seeds open only for the exact World, purpose or
//! `RequestKey` they were sealed for, and only under the master key that sealed
//! them. Transplanting a sealed blob into another World, purpose or roll
//! request must fail closed instead of yielding a signing key or reusing a seed.

use atproto_identity::key::to_public;
use motet_dice::{Limits, SEED_ALGORITHM_VERSION, SEED_LEN, parse};
use motet_rules::dice::{
    Audience, Dice, Eligibility, Epoch, Inputs, Opportunity, Outcome, Phase, Request, RequestKey, SlotKey,
};
use motet_rules::{Cid, Did, OperationId, RecordUri, SceneId, StrongRef};
use motet_tenor::dice::evaluate_sealed;
use motet_tenor::keys::{KeyError, MasterKey, Purpose, generate};
use proptest::prelude::*;

const PURPOSES: [Purpose; 3] = [Purpose::Signing, Purpose::Kem, Purpose::Rotation];

fn public(key: &atproto_identity::key::KeyData) -> String {
    to_public(key).expect("public half").to_string()
}

fn arbitrary_segment() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-z0-9:/._-]{0,16}",
        proptest::collection::vec(
            prop_oneof![Just(0_u8), Just(b'/'), Just(b':'), Just(b'a'), Just(b'b')],
            0..10
        )
        .prop_map(|bytes| String::from_utf8(bytes).expect("ASCII and NUL bytes are valid UTF-8")),
    ]
}

fn arbitrary_request_key() -> impl Strategy<Value = RequestKey> {
    let audience = prop_oneof![
        Just(Audience::Public),
        arbitrary_segment().prop_map(|space| Audience::Space {
            space: RecordUri::new(space),
        }),
    ];
    (audience, arbitrary_segment(), arbitrary_segment(), arbitrary_segment()).prop_map(
        |(audience, author, collection, rkey)| RequestKey {
            audience,
            author: Did::new(author),
            collection,
            rkey,
        },
    )
}

/// World keys open only for their original `(MasterKey, World, Purpose)`.
/// Catches omitting World or Purpose from `XChaCha20Poly1305` associated data.
#[test]
fn a_sealed_key_opens_only_where_it_was_sealed() {
    let master = MasterKey::generate().expect("master key");
    let other_master = MasterKey::generate().expect("master key");
    let (world, other_world) = (Did::new("did:plc:world-a"), Did::new("did:plc:world-b"));

    for purpose in PURPOSES {
        let key = generate(purpose).expect("key");
        let sealed = master.seal(&world, purpose, &key).expect("seal");

        let opened = master.unseal(&world, purpose, &sealed).expect("opens where sealed");
        assert_eq!(public(&opened), public(&key), "{purpose:?} round-trips");

        assert!(matches!(
            master.unseal(&other_world, purpose, &sealed),
            Err(KeyError::Unseal)
        ));
        for other_purpose in PURPOSES.into_iter().filter(|p| *p != purpose) {
            assert!(
                matches!(master.unseal(&world, other_purpose, &sealed), Err(KeyError::Unseal)),
                "{purpose:?} sealed, opened as {other_purpose:?}"
            );
        }
        assert!(matches!(
            other_master.unseal(&world, purpose, &sealed),
            Err(KeyError::Unseal)
        ));
    }
}

/// Bit flips in nonce, ciphertext or tag are rejected by AEAD verification.
/// Catches unauthenticated encryption or ignoring the authentication tag.
#[test]
fn a_tampered_sealed_key_does_not_open() {
    let master = MasterKey::generate().expect("master key");
    let world = Did::new("did:plc:world-a");
    let sealed = master
        .seal(&world, Purpose::Signing, &generate(Purpose::Signing).expect("key"))
        .expect("seal");
    for i in 1..sealed.len() {
        let mut tampered = sealed.clone();
        if let Some(byte) = tampered.get_mut(i) {
            *byte ^= 1;
        }
        assert!(
            master.unseal(&world, Purpose::Signing, &tampered).is_err(),
            "flipping byte {i} still opened"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// A sealed dice seed opens only for the exact `(MasterKey, World, RequestKey)`,
    /// even when fields contain embedded NULs or delimiters, and never crosses into
    /// `Purpose` keys. Catches delimiter collisions in AAD encoding or missing Space/rkey binding.
    #[test]
    fn dice_seeds_are_bound_to_exact_world_and_request_without_delimiter_collisions(
        master_bytes in any::<[u8; 32]>(),
        other_master_bytes in any::<[u8; 32]>(),
        world_a in arbitrary_segment().prop_map(Did::new),
        world_b in arbitrary_segment().prop_map(Did::new),
        req_a in arbitrary_request_key(),
        req_b in arbitrary_request_key(),
        seed in any::<[u8; SEED_LEN]>(),
    ) {
        let master = MasterKey::from_bytes(&master_bytes);
        let sealed = master.seal_dice_seed(&world_a, &req_a, &seed).expect("seal seed");
        let opened = master.unseal_dice_seed(&world_a, &req_a, &sealed).expect("unseal matching context");
        prop_assert_eq!(opened, seed);

        if (&world_a, &req_a) != (&world_b, &req_b) {
            prop_assert!(
                matches!(master.unseal_dice_seed(&world_b, &req_b, &sealed), Err(KeyError::Unseal)),
                "seed opened under distinct context ({world_b:?}, {req_b:?})"
            );
        }
        if master_bytes != other_master_bytes {
            let other_master = MasterKey::from_bytes(&other_master_bytes);
            prop_assert!(matches!(other_master.unseal_dice_seed(&world_a, &req_a, &sealed), Err(KeyError::Unseal)));
        }
        for purpose in PURPOSES {
            prop_assert!(matches!(master.unseal(&world_a, purpose, &sealed), Err(KeyError::Unseal)));
        }
    }

    /// Repeatedly unsealing and rolling the same sealed seed produces identical rolls,
    /// while tampered bytes or unknown formats fail before evaluation. Catches mixing
    /// fresh randomness into `evaluate_sealed` or accepting corrupted ciphertexts.
    #[test]
    fn sealed_seed_evaluates_deterministically_and_rejects_tampering(
        master_bytes in any::<[u8; 32]>(),
        seed in any::<[u8; SEED_LEN]>(),
        flip_index in 0..100usize,
    ) {
        let master = MasterKey::from_bytes(&master_bytes);
        let world = Did::new("did:plc:world");
        let request = RequestKey {
            audience: Audience::Public,
            author: Did::new("did:plc:alice"),
            collection: "at.motet.pilot.roll.request".into(),
            rkey: "3kxyz".into(),
        };
        let expr = parse("4d6kh3+2d20kl1").expect("valid expression");
        let sealed = master.seal_dice_seed(&world, &request, &seed).expect("seal");

        let first = evaluate_sealed(&master, &world, &request, &sealed, &expr, Limits::default())
            .expect("unseal first")
            .expect("roll first");
        let second = evaluate_sealed(&master, &world, &request, &sealed, &expr, Limits::default())
            .expect("unseal second")
            .expect("roll second");
        prop_assert_eq!(first, second);

        let mut tampered = sealed.clone();
        let idx = 1 + (flip_index % (tampered.len() - 1));
        tampered[idx] ^= 1;
        prop_assert!(matches!(
            evaluate_sealed(&master, &world, &request, &tampered, &expr, Limits::default()),
            Err(KeyError::Unseal)
        ));

        let mut wrong_version = sealed;
        wrong_version[0] = 99;
        prop_assert!(matches!(
            evaluate_sealed(&master, &world, &request, &wrong_version, &expr, Limits::default()),
            Err(KeyError::UnknownFormat(99))
        ));
    }

    /// Committing a sealed seed at `Accepted` allows a restarted or recovered
    /// shard to unseal and evaluate the exact same roll without burning the slot.
    /// Catches key-context mismatches between `rules::dice::Request` and `MasterKey`.
    #[test]
    fn accepted_request_replays_identical_roll_across_crash_and_recovery(
        master_bytes in any::<[u8; 32]>(),
        seed in any::<[u8; SEED_LEN]>(),
    ) {
        let master = MasterKey::from_bytes(&master_bytes);
        let world = Did::new("did:plc:world");
        let action_ref = StrongRef::new(RecordUri::new("at://did:plc:world/action/1"), Cid::new("cid-action"));
        let opp_ref = StrongRef::new(RecordUri::new("at://did:plc:world/opp/1"), Cid::new("cid-opp"));
        let inputs = Inputs {
            scene: SceneId::new("scene-1"),
            audience: Audience::Public,
            audience_generation: 1,
            action: Some(action_ref.clone()),
            expression: "3d6+2".into(),
            grammar: "motet-dice/1".into(),
            rules_version: "rules/1".into(),
            sheet: None,
            algorithm_version: SEED_ALGORITHM_VERSION.into(),
            limits_policy_version: "limits/1".into(),
        };
        let mut live = Dice::new(world.clone(), Epoch(0));
        live.open(Opportunity {
            reference: opp_ref.clone(),
            slot: SlotKey {
                world: world.clone(),
                action: action_ref.uri,
                actor: Did::new("did:plc:alice"),
                slot: "check".into(),
            },
            epoch: Epoch(0),
            inputs: inputs.clone(),
        })
        .expect("open slot");

        let key = RequestKey {
            audience: Audience::Public,
            author: Did::new("did:plc:alice"),
            collection: "at.motet.pilot.roll.request".into(),
            rkey: "3kroll1".into(),
        };
        let sealed_seed = master.seal_dice_seed(&world, &key, &seed).expect("seal seed");
        let req = Request {
            world: world.clone(),
            key: key.clone(),
            cid: Cid::new("cid-req"),
            epoch: Epoch(0),
            opportunity: Some(opp_ref),
            inputs,
            authority_revision: 1,
            result_uri: RecordUri::new("at://did:plc:world/at.motet.pilot.roll.result/3kroll1"),
            sealed_seed,
        };
        live.reserve(OperationId::new("op-1"), req, Eligibility::Eligible).expect("reserve");
        let mut recovered = live.clone();
        recovered.recover(Epoch(1)).expect("recover");

        let expr = parse("3d6+2").expect("valid");
        let live_receipt = live.receipt(&key).expect("live receipt");
        let live_roll = evaluate_sealed(&master, &world, &key, &live_receipt.request.sealed_seed, &expr, Limits::default())
            .expect("unseal live")
            .expect("roll live");
        live.record(&key, Outcome::Rolled(serde_json::to_vec(&live_roll).expect("encode")))
            .expect("record live");

        let rec_receipt = recovered.receipt(&key).expect("recovered receipt");
        prop_assert_eq!(&rec_receipt.phase, &Phase::Accepted);
        let rec_roll = evaluate_sealed(&master, &world, &key, &rec_receipt.request.sealed_seed, &expr, Limits::default())
            .expect("unseal recovered")
            .expect("roll recovered");
        recovered
            .record(&key, Outcome::Rolled(serde_json::to_vec(&rec_roll).expect("encode")))
            .expect("record recovered");

        prop_assert_eq!(live_roll, rec_roll);
        prop_assert_eq!(live.receipt(&key), recovered.receipt(&key));
    }
}
