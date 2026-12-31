//! Every key the shard's database holds is built here, so no two parts of
//! the tenor can write under the same prefix by accident.
//!
//! | Prefix      | Holds                                                  |
//! | ----------- | ------------------------------------------------------ |
//! | `meta/`     | the applied marker, the rules checkpoint, event seq    |
//! | `w/{did}/`  | per-World info, rules and archive state                |
//! | `k/{did}/`  | the World's keys, sealed under the master key          |
//! | `b/{did}/`  | the World's repo blocks, by CID bytes                  |
//! | `h/`, `r/`  | repo heads and record indexes (the repo module)        |
//! | `e/`        | firehose events by sequence number                     |
//! | `n/`        | handles (the identity module)                          |
//! | `q/`        | reservations, their sealed keys and creation receipts   |
//! | `v/`, `x/`  | reserved handles and reservation expiry order           |
//! | `o/`        | owner-scoped reservation operations                     |
//! | `s/`        | Spaces (the spaces module)                             |
//! | `p/`        | admission publication queue and receipts               |
//! | `c/`        | scene, membership and settings operation receipts      |
//! | `d/`        | public rolls, their operation aliases and result TIDs  |
//! | `a/`        | private applications, pending index and receipts       |
//! | `m/`        | pending World invitations by recipient                 |
//! | `t/`        | spent member service tokens and their expiry order     |
//! | `u/`        | scene tools, private settings and table records        |
//! | `z/`        | deleted Worlds whose data is still being removed       |
//!
//! DIDs contain no `/`, so they can be a path component as they are. A
//! component that can contain `/` is followed by `\0` instead.

use atproto_space::SpaceUri;
use motet_rules::Did;

use crate::keys::Purpose;

/// The last log segment written to the database.
pub const APPLIED: &[u8] = b"meta/applied";
/// The log segment the rules snapshots under `w/{did}/rules` were taken at.
pub const RULES_AT: &[u8] = b"meta/rules_at";
/// The next firehose sequence number to assign.
pub const EVENT_SEQ: &[u8] = b"meta/event_seq";

/// Every World's rules snapshot; `w/{did}/rules`.
pub const WORLDS: &[u8] = b"w/";
const RULES_SUFFIX: &[u8] = b"/rules";
pub(crate) const SCENE_POLICY_SUFFIX: &[u8] = b"/members-only-scenes";

/// Firehose events, ordered by sequence number.
pub const EVENTS: &[u8] = b"e/";

/// Unsigned reservations in expiry order; submitting intents never expire.
pub const RESERVATION_EXPIRIES: &[u8] = b"x/";
pub(crate) const MEMBERS_RESERVATION_EXPIRIES: &[u8] = b"x-members/";

/// Unpublished admissions and closings, captured with their rules decisions.
pub const PUBLICATIONS: &[u8] = b"p/queue/";

const PUBLICATION_OPERATIONS: &[u8] = b"p/operation/";
const PUBLICATION_LATEST: &[u8] = b"p/latest/";

/// The next per-shard publication decision sequence.
pub const PUBLICATION_SEQ: &[u8] = b"p/next";

/// Spent member service tokens, ordered by expiration for bounded cleanup.
pub const SERVICE_TOKEN_EXPIRIES: &[u8] = b"t/expiry/";
/// Greatest time used to expire a spent token, persisted across clock rollback.
pub const SERVICE_TOKEN_CLOCK: &[u8] = b"t/clock";
/// Pending Space delegation origins, ordered by their expiration.
pub const SPACE_DELEGATION_EXPIRY: &[u8] = b"s/delegation-origin-expiry/";
/// Cross-World credential reverse entries, ordered by credential expiration.
pub const SPACE_DELEGATED_CREDENTIAL_EXPIRY: &[u8] = b"s/delegated-credential-expiry/";
/// Issued Space credentials, ordered by retention expiration.
pub const SPACE_CREDENTIAL_EXPIRY: &[u8] = b"s/credential-expiry/";
/// Spent Space delegation tokens, ordered by replay expiration.
pub const SPACE_DELEGATION_REPLAY_EXPIRY: &[u8] = b"s/delegation-replay-expiry/";
/// Spent client attestations, ordered by replay expiration.
pub const SPACE_ATTESTATION_REPLAY_EXPIRY: &[u8] = b"s/attestation-replay-expiry/";

/// The issuer and token ID identify a token regardless of its request body.
#[must_use]
pub fn service_token(issuer: &Did, jti: &str) -> Vec<u8> {
    join(&[b"t/token/", issuer.as_str().as_bytes(), b"/", jti.as_bytes()])
}

#[must_use]
pub fn service_token_expiry(expires: u64, issuer: &Did, jti: &str) -> Vec<u8> {
    join(&[
        SERVICE_TOKEN_EXPIRIES,
        &expires.to_be_bytes(),
        issuer.as_str().as_bytes(),
        b"/",
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn service_token_expiry_time(key: &[u8]) -> Option<u64> {
    let bytes = key.strip_prefix(SERVICE_TOKEN_EXPIRIES)?.get(..8)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

#[must_use]
pub fn space_delegation_origins(world: &Did) -> Vec<u8> {
    space_delegation_origin(world, "")
}

/// A World-issued Space delegation is bound to its requesting member.
#[must_use]
pub fn space_delegation_origin(world: &Did, jti: &str) -> Vec<u8> {
    join(&[
        b"s/delegation-origin/",
        world.as_str().as_bytes(),
        b"\0",
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn space_delegation_expiry(expires: u64, world: &Did, jti: &str) -> Vec<u8> {
    join(&[
        SPACE_DELEGATION_EXPIRY,
        &expires.to_be_bytes(),
        world.as_str().as_bytes(),
        b"\0",
        jti.as_bytes(),
    ])
}

/// Credentials obtained through a locally hosted World's delegations.
#[must_use]
pub fn space_delegated_credentials(world: &Did) -> Vec<u8> {
    space_delegated_credential(world, &[])
}

#[must_use]
pub fn space_delegated_credential(world: &Did, credential: &[u8]) -> Vec<u8> {
    join(&[b"s/delegated-credential/", world.as_str().as_bytes(), b"\0", credential])
}

#[must_use]
pub fn space_delegated_credential_expiry(expires: u64, world: &Did, credential: &[u8]) -> Vec<u8> {
    join(&[
        SPACE_DELEGATED_CREDENTIAL_EXPIRY,
        &expires.to_be_bytes(),
        world.as_str().as_bytes(),
        b"\0",
        credential,
    ])
}

#[must_use]
pub fn publication(sequence: u64) -> Vec<u8> {
    join(&[b"p/receipt/", &sequence.to_be_bytes()])
}

/// Big-endian sequences preserve decision order, independent of post CIDs.
#[must_use]
pub fn publication_queue(sequence: u64) -> Vec<u8> {
    join(&[PUBLICATIONS, &sequence.to_be_bytes()])
}

/// Operation identities deduplicate retries, not later identical post bytes.
#[must_use]
pub fn publication_operation(world: &Did, operation: &motet_rules::OperationId) -> Vec<u8> {
    join(&[
        PUBLICATION_OPERATIONS,
        &(world.as_str().len() as u64).to_be_bytes(),
        world.as_str().as_bytes(),
        operation.as_str().as_bytes(),
    ])
}

/// Only the public roll.request collection uses this prefix. Never key by CID.
pub(crate) fn public_roll(world: &Did, author: &Did, rkey: &str) -> Vec<u8> {
    join(&[
        b"d/public/",
        world.as_str().as_bytes(),
        b"/",
        author.as_str().as_bytes(),
        b"/",
        rkey.as_bytes(),
    ])
}

pub(crate) fn roll_operation(world: &Did, op: &motet_rules::OperationId) -> Vec<u8> {
    join(&[b"d/operation/", world.as_str().as_bytes(), b"/", op.as_str().as_bytes()])
}

pub(crate) fn last_roll_tid(world: &Did) -> Vec<u8> {
    join(&[b"d/last/", world.as_str().as_bytes()])
}

/// Idempotency receipts are isolated by World and verified actor.
#[must_use]
pub fn scene_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    join(&[
        b"c/scene/",
        world.as_str().as_bytes(),
        b"/",
        actor.as_str().as_bytes(),
        b"/",
        operation.as_bytes(),
    ])
}

pub(crate) fn membership_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    format!("c/membership/{world}/{actor}/{operation}").into_bytes()
}

pub(crate) fn character_listing_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    format!("c/character-listing/{world}/{actor}/{op}").into_bytes()
}

pub(crate) fn campaign(world: &Did, audience: &str) -> Vec<u8> {
    format!("u/{world}/campaign/{audience}").into_bytes()
}

pub(crate) fn campaign_item(world: &Did, audience: &str, id: &str) -> Vec<u8> {
    format!("u/{world}/campaign-item/{audience}/{id}").into_bytes()
}

pub(crate) fn campaign_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "campaign-op", actor, op)
}

pub(crate) fn scene_tools(world: &Did, scene: &str) -> Vec<u8> {
    private_operation(world, "scene-tools", world, scene)
}

pub(crate) fn scene_tools_member(world: &Did, member: &str) -> Vec<u8> {
    private_operation(world, "scene-tools-member", world, member)
}

pub(crate) fn scene_tools_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "scene-tools-op", actor, op)
}

pub(crate) fn character_review(world: &Did) -> Vec<u8> {
    format!("u/{world}/character-review").into_bytes()
}

pub(crate) fn character_review_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "character-review-op", actor, op)
}

pub(crate) fn member_character(world: &Did, id: &str) -> Vec<u8> {
    format!("u/{world}/character/{id}").into_bytes()
}

pub(crate) fn member_character_name(world: &Did, id: &str) -> Vec<u8> {
    format!("u/{world}/character-name/{id}").into_bytes()
}

pub(crate) fn last_character_tid(world: &Did) -> Vec<u8> {
    format!("u/{world}/last-character").into_bytes()
}

// Keep the player's DID and any free text in the operation key out of the log.
pub(crate) fn member_character_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "character-op", actor, op)
}

fn private_operation(world: &Did, kind: &str, actor: &Did, op: &str) -> Vec<u8> {
    use sha2::{Digest as _, Sha256};

    let digest = Sha256::new()
        .chain_update(actor.as_str())
        .chain_update(b"/")
        .chain_update(op)
        .finalize();
    join(&[format!("u/{world}/{kind}/").as_bytes(), &digest])
}

pub(crate) fn scene_turn(world: &Did, scene: &str) -> Vec<u8> {
    format!("u/{world}/turn/{scene}").into_bytes()
}

pub(crate) fn turn_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    format!("c/turn/{world}/{actor}/{operation}").into_bytes()
}

pub(crate) fn away_prefix(world: &Did) -> Vec<u8> {
    format!("u/{world}/away/").into_bytes()
}

pub(crate) fn away(world: &Did, member: &str) -> Vec<u8> {
    join(&[&away_prefix(world), member.as_bytes()])
}

pub(crate) fn away_role(world: &Did, role: &str) -> Vec<u8> {
    format!("u/{world}/role/{role}").into_bytes()
}

pub(crate) fn away_revision(world: &Did, member: &str) -> Vec<u8> {
    format!("u/{world}/revision/{member}").into_bytes()
}

pub(crate) fn away_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    format!("c/away/{world}/{actor}/{operation}").into_bytes()
}

pub(crate) fn management_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    format!("c/management/{world}/{actor}/{operation}").into_bytes()
}

pub(crate) fn lore_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    format!("c/lore/{world}/{actor}/{operation}").into_bytes()
}

pub(crate) fn invitation(world: &Did, member: &str) -> Vec<u8> {
    format!("m/{world}/{member}").into_bytes()
}

pub(crate) fn application(world: &Did, member: &str) -> Vec<u8> {
    format!("a/{world}/current/{member}").into_bytes()
}

pub(crate) fn converted_settings(world: &Did) -> Vec<u8> {
    format!("u/{world}/converted-settings").into_bytes()
}

pub(crate) fn converted_settings_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "converted-settings-op", actor, op)
}

pub(crate) fn roster_consent(world: &Did, player: &str) -> Vec<u8> {
    // One sealed slot per World and player. Keep the raw player DID out of the key.
    private_operation(world, "roster-consent", world, player)
}

pub(crate) fn gm_role(world: &Did, member: &str) -> Vec<u8> {
    format!("u/{world}/gm-role/{member}").into_bytes()
}

pub(crate) fn moderation_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "moderation-op", actor, op)
}

pub(crate) fn moderation_revision(world: &Did, member: &Did) -> Vec<u8> {
    format!("u/{world}/moderation-rev/{member}").into_bytes()
}

pub(crate) fn gm_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "gm-op", actor, op)
}

pub(crate) fn application_reviewer(world: &Did, member: &str) -> Vec<u8> {
    format!("a/{world}/reviewer/{member}").into_bytes()
}

pub(crate) fn pending_application(world: &Did, member: &str) -> Vec<u8> {
    format!("a/{world}/pending/{member}").into_bytes()
}

pub(crate) fn application_operation(world: &Did, actor: &Did, operation: &str) -> Vec<u8> {
    use sha2::{Digest as _, Sha256};

    let mut digest = Sha256::new();
    digest.update(world.as_str());
    digest.update(b"/");
    digest.update(actor.as_str());
    digest.update(b"/");
    digest.update(operation);
    join(&[b"a/operation/", &digest.finalize()])
}

/// The last publication decision for a post, including closings.
#[must_use]
pub fn publication_latest(world: &Did, post: &motet_rules::RecordUri) -> Vec<u8> {
    join(&[
        PUBLICATION_LATEST,
        &(world.as_str().len() as u64).to_be_bytes(),
        world.as_str().as_bytes(),
        post.as_str().as_bytes(),
    ])
}

fn join(parts: &[&[u8]]) -> Vec<u8> {
    let mut key = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for part in parts {
        key.extend_from_slice(part);
    }
    key
}

#[must_use]
pub fn world_info(world: &Did) -> Vec<u8> {
    join(&[b"w/", world.as_str().as_bytes(), b"/info"])
}

#[must_use]
pub fn world_archive(world: &Did) -> Vec<u8> {
    join(&[WORLDS, world.as_str().as_bytes(), b"/archived"])
}

/// What remains of a deleted World.
pub(crate) fn world_tombstone(world: &Did) -> Vec<u8> {
    join(&[WORLDS, world.as_str().as_bytes(), b"/deleted"])
}

/// Deleted Worlds that still have data to remove.
pub(crate) const WORLD_PURGES: &[u8] = b"z/";

pub(crate) fn world_purge(world: &Did) -> Vec<u8> {
    join(&[WORLD_PURGES, world.as_str().as_bytes()])
}

/// Every prefix holding only one World's rows. Its identity, keys and Space
/// inventory go with the World, and issued credentials expire on their own.
/// A key family added for a World belongs here too.
pub(crate) fn world_rows(world: &Did) -> Vec<Vec<u8>> {
    let did = world.as_str();
    let mut prefixes: Vec<Vec<u8>> = [
        "b",
        "r",
        "h",
        "u",
        "m",
        "a",
        "c/scene",
        "c/membership",
        "c/character-listing",
        "c/turn",
        "c/away",
        "c/management",
        "c/lore",
        "d/public",
        "d/operation",
        "s/repo",
        "s/members",
    ]
    .into_iter()
    .map(|family| format!("{family}/{did}/").into_bytes())
    .collect();
    for family in ["writer", "revision", "sequence", "registration", "revoked"] {
        prefixes.push(format!("s/notify/{family}/at:space/{did}/").into_bytes());
    }
    for family in [PUBLICATION_OPERATIONS, PUBLICATION_LATEST] {
        prefixes.push(join(&[family, &(did.len() as u64).to_be_bytes(), did.as_bytes()]));
    }
    prefixes.push(last_roll_tid(world));
    prefixes
}

/// The receipt that a publication operation row points to.
pub(crate) fn operation_publication(key: &[u8], sequence: &[u8]) -> Option<Vec<u8>> {
    let sequence = <[u8; 8]>::try_from(sequence).ok()?;
    key.starts_with(PUBLICATION_OPERATIONS)
        .then(|| publication(u64::from_be_bytes(sequence)))
}

#[must_use]
pub fn members_only_scenes(world: &Did) -> Vec<u8> {
    join(&[WORLDS, world.as_str().as_bytes(), SCENE_POLICY_SUFFIX])
}

#[must_use]
pub fn world_rules(world: &Did) -> Vec<u8> {
    join(&[b"w/", world.as_str().as_bytes(), RULES_SUFFIX])
}

/// The World a `w/{did}/rules` key belongs to, or `None` for any other key
/// under `w/`.
#[must_use]
pub fn rules_world(key: &[u8]) -> Option<&str> {
    let did = key.strip_prefix(WORLDS)?.strip_suffix(RULES_SUFFIX)?;
    std::str::from_utf8(did).ok().filter(|d| !d.contains('/'))
}

#[must_use]
pub fn sealed_key(world: &Did, purpose: Purpose) -> Vec<u8> {
    join(&[b"k/", world.as_str().as_bytes(), b"/", purpose.as_str().as_bytes()])
}

/// The prefix of one World's repo blocks.
#[must_use]
pub fn blocks(world: &Did) -> Vec<u8> {
    join(&[b"b/", world.as_str().as_bytes(), b"/"])
}

#[must_use]
pub fn block(world: &Did, cid: &[u8]) -> Vec<u8> {
    join(&[b"b/", world.as_str().as_bytes(), b"/", cid])
}

/// Zero-padded so byte order is numeric order.
#[must_use]
pub fn event(seq: u64) -> Vec<u8> {
    join(&[EVENTS, format!("{seq:020}").as_bytes()])
}

/// The sequence number of an `e/` key.
#[must_use]
pub fn event_seq(key: &[u8]) -> Option<u64> {
    std::str::from_utf8(key.strip_prefix(EVENTS)?).ok()?.parse().ok()
}

/// Current repo heads and retained revisions. Only keys without a second
/// slash are current heads.
pub const REPO_HEADS: &[u8] = b"h/";

#[must_use]
pub fn repo_head(world: &Did) -> Vec<u8> {
    join(&[REPO_HEADS, world.as_str().as_bytes()])
}

#[must_use]
pub fn repo_revision(world: &Did, rev: &str) -> Vec<u8> {
    join(&[REPO_HEADS, world.as_str().as_bytes(), b"/", rev.as_bytes()])
}

#[must_use]
pub fn repo_records(world: &Did, collection: Option<&str>) -> Vec<u8> {
    collection.map_or_else(
        || join(&[b"r/", world.as_str().as_bytes(), b"/"]),
        |collection| join(&[b"r/", world.as_str().as_bytes(), b"/", collection.as_bytes(), b"/"]),
    )
}

#[must_use]
pub fn repo_record(world: &Did, collection: &str, rkey: &str) -> Vec<u8> {
    join(&[
        b"r/",
        world.as_str().as_bytes(),
        b"/",
        collection.as_bytes(),
        b"/",
        rkey.as_bytes(),
    ])
}

#[must_use]
pub fn handle(handle: &str) -> Vec<u8> {
    join(&[b"n/", handle.as_bytes()])
}

#[must_use]
pub fn reserved_handle(handle: &str) -> Vec<u8> {
    join(&[b"v/", handle.as_bytes()])
}

#[must_use]
pub fn reservation(reservation: &str) -> Vec<u8> {
    join(&[b"q/", reservation.as_bytes(), b"/info"])
}

#[must_use]
pub fn reservation_op(owner: &Did, op: &str) -> Vec<u8> {
    join(&[b"o/", owner.as_str().as_bytes(), b"/", op.as_bytes()])
}

#[must_use]
pub fn reserved_key(reservation: &str, purpose: Purpose) -> Vec<u8> {
    join(&[b"q/", reservation.as_bytes(), b"/", purpose.as_str().as_bytes()])
}

#[must_use]
pub fn reservation_expiry(reservation: &str, expires: u64) -> Vec<u8> {
    reservation_expiry_key(RESERVATION_EXPIRIES, reservation, expires)
}

pub(crate) fn members_reservation_expiry(reservation: &str, expires: u64) -> Vec<u8> {
    reservation_expiry_key(MEMBERS_RESERVATION_EXPIRIES, reservation, expires)
}

pub(crate) fn quarantined_reservation_expiry(key: &[u8]) -> Vec<u8> {
    join(&[b"x-quarantine/", key])
}

fn reservation_expiry_key(prefix: &[u8], reservation: &str, expires: u64) -> Vec<u8> {
    join(&[
        prefix,
        format!("{expires:020}").as_bytes(),
        b"/",
        reservation.as_bytes(),
    ])
}

/// Every issued credential of a World, including secret and deleted Spaces.
#[must_use]
pub fn space_credentials(world: &Did) -> Vec<u8> {
    join(&[b"s/credential/", world.as_str().as_bytes(), b"/"])
}

#[must_use]
pub fn space_credential(space: &str, world: &Did, jti: &str) -> Vec<u8> {
    join(&[
        b"s/credential/",
        world.as_str().as_bytes(),
        b"/",
        space.as_bytes(),
        b"\0",
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn space_credential_expiry(expires: u64, credential: &[u8]) -> Vec<u8> {
    join(&[SPACE_CREDENTIAL_EXPIRY, &expires.to_be_bytes(), credential])
}

pub(crate) fn admission_op_slot(digest: &[u8; 32]) -> Vec<u8> {
    join(&[b"s/admission-op/", digest])
}

pub(crate) fn admission_token_slot(digest: &[u8; 32]) -> Vec<u8> {
    join(&[b"s/admission-token/", digest])
}

/// Replay identities are issuer-scoped; a length prefix prevents ambiguous joins.
#[must_use]
pub fn space_delegation_replay(issuer: &str, jti: &str) -> Vec<u8> {
    join(&[
        b"s/delegation-replay/",
        &(issuer.len() as u64).to_be_bytes(),
        issuer.as_bytes(),
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn space_delegation_replay_expiry(expires: u64, issuer: &str, jti: &str) -> Vec<u8> {
    join(&[
        SPACE_DELEGATION_REPLAY_EXPIRY,
        &expires.to_be_bytes(),
        &(issuer.len() as u64).to_be_bytes(),
        issuer.as_bytes(),
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn space_attestation_replay(issuer: &str, jti: &str) -> Vec<u8> {
    join(&[
        b"s/attestation-replay/",
        &(issuer.len() as u64).to_be_bytes(),
        issuer.as_bytes(),
        jti.as_bytes(),
    ])
}

#[must_use]
pub fn space_attestation_replay_expiry(expires: u64, issuer: &str, jti: &str) -> Vec<u8> {
    join(&[
        SPACE_ATTESTATION_REPLAY_EXPIRY,
        &expires.to_be_bytes(),
        &(issuer.len() as u64).to_be_bytes(),
        issuer.as_bytes(),
        jti.as_bytes(),
    ])
}

// The repo owner and Space authority are separate identities. Keeping both
// prevents two authors in the same Space from sharing a commitment.
fn space_store_key(owner: &Did, space: &SpaceUri, kind: &[u8], suffix: &[&[u8]]) -> Vec<u8> {
    let prefix: &[&[u8]] = &[
        b"s/",
        kind,
        b"/",
        owner.as_str().as_bytes(),
        b"/",
        space.space_did.as_bytes(),
        b"/",
        space.space_type.as_str().as_bytes(),
        b"/",
        space.space_key.as_str().as_bytes(),
        b"/",
    ];
    let mut key = Vec::with_capacity(prefix.iter().chain(suffix).map(|part| part.len()).sum());
    for part in prefix.iter().chain(suffix) {
        key.extend_from_slice(part);
    }
    key
}

/// Full record-set hash state and revision, not the wire commitment digest.
#[must_use]
pub fn space_repo_state(owner: &Did, space: &SpaceUri) -> Vec<u8> {
    space_store_key(owner, space, b"repo", &[b"state"])
}

/// All record rows, or one collection's rows in record-key order.
#[must_use]
pub fn space_records(owner: &Did, space: &SpaceUri, collection: Option<&str>) -> Vec<u8> {
    collection.map_or_else(
        || space_store_key(owner, space, b"repo", &[b"records/"]),
        |collection| space_store_key(owner, space, b"repo", &[b"records/", collection.as_bytes(), b"/"]),
    )
}

#[must_use]
pub fn space_record(owner: &Did, space: &SpaceUri, collection: &str, rkey: &str) -> Vec<u8> {
    space_store_key(
        owner,
        space,
        b"repo",
        &[b"records/", collection.as_bytes(), b"/", rkey.as_bytes()],
    )
}

/// Reads a collection from a row key under a `space_records(_, _, None)` prefix.
#[must_use]
pub fn space_record_collection<'a>(prefix: &[u8], key: &'a [u8]) -> Option<&'a str> {
    let path = std::str::from_utf8(key.strip_prefix(prefix)?).ok()?;
    Some(path.split_once('/')?.0)
}

/// Record operations in `(rev, idx)` order, retained indefinitely.
#[must_use]
pub fn space_repo_oplog(owner: &Did, space: &SpaceUri) -> Vec<u8> {
    space_store_key(owner, space, b"repo", &[b"oplog/"])
}

/// A big-endian index keeps batches larger than ten operations in order.
#[must_use]
pub fn space_repo_op(owner: &Did, space: &SpaceUri, rev: &str, idx: u32) -> Vec<u8> {
    space_store_key(
        owner,
        space,
        b"repo",
        &[b"oplog/", rev.as_bytes(), b"/", &idx.to_be_bytes()],
    )
}

/// Full member-set hash state and revision, separate from the record set.
#[must_use]
pub fn space_member_state(owner: &Did, space: &SpaceUri) -> Vec<u8> {
    space_store_key(owner, space, b"members", &[b"state"])
}

/// Member rows in DID order.
#[must_use]
pub fn space_members(owner: &Did, space: &SpaceUri) -> Vec<u8> {
    space_store_key(owner, space, b"members", &[b"rows/"])
}

#[must_use]
pub fn space_member(owner: &Did, space: &SpaceUri, did: &str) -> Vec<u8> {
    space_store_key(owner, space, b"members", &[b"rows/", did.as_bytes()])
}

/// Member operations retained with the member commitment.
#[must_use]
pub fn space_member_oplog(owner: &Did, space: &SpaceUri) -> Vec<u8> {
    space_store_key(owner, space, b"members", &[b"oplog/"])
}

#[must_use]
pub fn space_member_op(owner: &Did, space: &SpaceUri, rev: &str, idx: u32) -> Vec<u8> {
    space_store_key(
        owner,
        space,
        b"members",
        &[b"oplog/", rev.as_bytes(), b"/", &idx.to_be_bytes()],
    )
}

/// Durable Space notifications, ordered by their next delivery time.
pub const SPACE_NOTIFY_OUTBOX: &[u8] = b"s/notify/outbox/";

#[must_use]
pub fn space_notify_outbox(due_ms: u64, id: &str) -> Vec<u8> {
    join(&[SPACE_NOTIFY_OUTBOX, &due_ms.to_be_bytes(), b"/", id.as_bytes()])
}

/// The next delivery time encoded in an outbox key.
#[must_use]
pub fn space_notify_due(key: &[u8]) -> Option<u64> {
    let bytes = key.strip_prefix(SPACE_NOTIFY_OUTBOX)?.get(..8)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

#[must_use]
pub fn space_notify_writers(space: &SpaceUri) -> Vec<u8> {
    join(&[b"s/notify/writer/", space.to_string().as_bytes(), b"\0"])
}

#[must_use]
pub fn space_notify_writer(space: &SpaceUri, writer: &str) -> Vec<u8> {
    join(&[&space_notify_writers(space), writer.as_bytes()])
}

#[must_use]
pub fn space_notify_revisions(space: &SpaceUri) -> Vec<u8> {
    join(&[b"s/notify/revision/", space.to_string().as_bytes(), b"\0"])
}

#[must_use]
pub fn space_notify_revision(space: &SpaceUri, rev: &str) -> Vec<u8> {
    join(&[&space_notify_revisions(space), rev.as_bytes()])
}

#[must_use]
pub fn space_notify_sequence(space: &SpaceUri) -> Vec<u8> {
    join(&[b"s/notify/sequence/", space.to_string().as_bytes()])
}

#[must_use]
pub fn space_notify_registrations(space: &SpaceUri) -> Vec<u8> {
    join(&[b"s/notify/registration/", space.to_string().as_bytes(), b"\0"])
}

#[must_use]
pub fn space_notify_registration(space: &SpaceUri, service: &str) -> Vec<u8> {
    join(&[&space_notify_registrations(space), service.as_bytes()])
}

#[must_use]
pub fn space_notify_revoked(space: &SpaceUri, jti: &str) -> Vec<u8> {
    join(&[
        b"s/notify/revoked/",
        space.to_string().as_bytes(),
        b"\0",
        jti.as_bytes(),
    ])
}

/// Host-private inventory, including secret and deleted Spaces.
#[must_use]
pub fn space_inventory(world: &Did) -> Vec<u8> {
    join(&[b"s/authority/", world.as_str().as_bytes(), b"/"])
}

#[must_use]
pub fn space_info(space: &SpaceUri) -> Vec<u8> {
    join(&[
        b"s/authority/",
        space.space_did.as_bytes(),
        b"/",
        space.space_type.as_str().as_bytes(),
        b"/",
        space.space_key.as_str().as_bytes(),
    ])
}

pub(crate) fn member_lore_index(world: &Did) -> Vec<u8> {
    format!("u/{world}/lore-index").into_bytes()
}

pub(crate) fn member_lore_history(world: &Did, page: &str) -> Vec<u8> {
    format!("u/{world}/lore-history/{page}").into_bytes()
}

pub(crate) fn member_lore_page(world: &Did, page: &str) -> Vec<u8> {
    format!("u/{world}/lore-page/{page}").into_bytes()
}

// A client can put private text in the operation key.
pub(crate) fn member_lore_operation(world: &Did, actor: &Did, op: &str) -> Vec<u8> {
    private_operation(world, "lore-op", actor, op)
}
