# 0024. Seal a random seed at acceptance and publish signed dice results

Status: Proposed

## Context and current code

The tenor must issue signed dice results that survive client retries, server
crashes and World migrations. Retrying a request must return the same result
rather than offering a second chance, and changing the request ID must not
reopen a restricted action's roll slot.

The tenor still sees outcomes first and remains trusted: as
[the backend plan](../plan.md) notes, signing a result authenticates its issuer,
not fair randomness.

Today the repository implements the deterministic evaluation core, pure
reservation/recovery state machine and tenor seed-sealing helpers, while live
XRPC issuance, attestation signing, publication and World export remain to be
wired:

- `crates/dice` (`motet_dice`, `#![forbid(unsafe_code)]`) parses integer dice
  expressions (`GRAMMAR_VERSION = "motet-dice/1"`) and evaluates `Expr::roll`
  against a fallible `Source` (`SourceError::{Failed, EntropyBudgetExhausted}`).
  `Limits` caps `max_values` (`1000`), `max_sides` (`1_000_000`) and
  `entropy_words` (`8_192`), returning typed `RollError` variants without
  panicking or falling back to biased modulo sampling. `SeededSource` turns a
  32-byte seed (`SEED_LEN = 32`, `SEED_ALGORITHM_VERSION = "motet-dice-chacha20/1"`)
  into a deterministic RFC 8439 §2.3 `ChaCha20` stream (`chacha20_block` with
  `nonce = [0; 12]`, `counter = 0, 1, ...`, little-endian `u32` words, pinned to
  the RFC 8439 §2.3.2 test vector) and samples faces through `uniform`.
- `crates/tenor/src/{dice.rs,keys.rs}` draws 32 bytes from `getrandom` via
  fallible `tenor::dice::draw_seed() -> Result<[u8; SEED_LEN], KeyError>` before
  reservation, seals and unseals seeds under `MasterKey::seal_dice_seed` and
  `MasterKey::unseal_dice_seed` (with injective length-prefixed AAD bound to
  `(world, request)` under `"motet-dice-seed/1"`, disjoint from `keys::Purpose`),
  and evaluates deterministically through `seal_fresh_seed`, `evaluate_seeded`,
  `evaluate_sealed` and `failure_code`.
- `crates/rules/src/dice.rs` (`motet_rules::dice`) models opportunities,
  restricted slots (`SlotKey`, `SlotState::{Open, Reserved, RecoveryUnresolved}`),
  seeded requests (`Request.sealed_seed`), three-phase transitions
  (`Phase::{Accepted, Recorded, Published}`) and older-checkpoint freezing
  (`Dice::recover`), covered by `crates/rules/tests/dice_properties.rs`.
- Draft `at.motet.pilot.roll.request` and `at.motet.pilot.roll.result` lexicons
  still need opportunity, audience, slot, seed-algorithm, explosion-trace and
  inline-attestation fields; generic World writes to roll results are already
  blocked by `tenor::authorization::protected`.
- `tenor::publication` currently publishes post admissions and closings; dice
  intents, live XRPC endpoints and owner exports are still to come.
- Pinned `atproto-attestation` computes CID-first inline signatures over record
  content, metadata and repository DID; verifying that the claimed World DID
  authorized the signing key requires a separate identity/PLC check.

This proposal builds on ADRs [0014](0014-tenor-state-in-slatedb.md),
[0018](0018-world-service-auth.md), [0021](0021-single-use-member-tokens.md) and
proposed [0022](0022-private-space-ingestion.md). The
[owner decisions](#owner-decisions-before-acceptance) remain open before live
issuance ships.

## Proposed approach

### Identify the request and reserve one roll per restricted action

#### A request identifies one attempt

A signed-in member calls through the AppView, or an independent client calls the
tenor directly, using a fresh single-use member service token for the exact XRPC
method ([ADR 0018](0018-world-service-auth.md),
[ADR 0021](0021-single-use-member-tokens.md)). Retries mint a fresh service
token while keeping the same request record and `OperationId`.

Each request is an immutable create-only record in the author's public repo or
the scene's Space repo, carrying its creation `Epoch` and explicit `Audience`
(`Public` or canonical `Space { space }`). The tenor reads back the exact
pinned `Cid` before reserving the roll. Private requests use ADR 0022's
create-only author-scoped TIDs with read-back reconciliation.

#### An opportunity permits one restricted roll

A World-authored, immutable `Opportunity` record opens one restricted roll slot
(for example, a GM opening one attempt for Alice to pick a lock). Its unique
`SlotKey` is `(world, action, actor, slot)`: `Epoch` records provenance, not
slot identity, so recovery into a new epoch never reopens an old action. Each
opportunity freezes `Inputs`: `scene`, `audience`, `audience_generation`,
`action` (`StrongRef`), canonical `expression`, `grammar`, `rules_version`,
optional character `sheet` (`StrongRef`), `algorithm_version` and
`limits_policy_version`.

Only an authorized GM procedure (or, later, a versioned game rule in the same
shard transaction) calls `Dice::open`; a roll request never opens an
opportunity and must match every field of `Inputs` (`Refusal::OpportunityMismatch`).
Free-form rolls omit `opportunity` and can never satisfy a restricted slot.
Check cast membership, sanctions and opportunity actor eligibility atomically
when calling `Dice::reserve`.

#### Preserve request and slot identities

`RequestKey` is `(audience, author, collection, rkey)`. `Dice::reserve` freezes
the first accepted `Cid`, `Inputs`, `result_uri` and nonempty `sealed_seed`
(`Refusal::EmptySeed` rejects an empty seed before any state change). Changing
the record payload or reusing an `OperationId` for another `RequestKey` returns
`Refusal::Conflict`. Subsequent requests for an already reserved `SlotKey`
return `Refusal::SlotConsumed`, disclosing the winning request reference only
to callers permitted to read that audience. Keep receipts through compaction as
long as replay or action references can reach them; enforce admission rate and
queue bounds before `reserve`.

### Seal a 32-byte seed at acceptance and evaluate deterministically

Keep `motet_rules::dice::Dice` pure and deterministic; never draw OS randomness
inside a replayed shard command.

1. **Draw and seal before acceptance:** Outside the replayed transition, call
   `tenor::dice::seal_fresh_seed(&master, &world, &request_key)` to draw
   `SEED_LEN` (32) bytes from `getrandom` (`draw_seed`) and AEAD-seal them under
   `MasterKey::seal_dice_seed`, bound to `(world, request_key)`. If `getrandom`
   fails (`KeyError::Random`), fail the HTTP call before `Dice::reserve`: no
   receipt is written and no restricted slot is consumed.
2. **`Phase::Accepted` (`Dice::reserve`):** Atomically commit the `Receipt`
   containing `sealed_seed`, the `SlotState::Reserved(request_key)` claim, the
   allocated `result_uri`, captured `Audience` + `audience_generation`, and the
   consumed member-token `jti` in the shard log.
3. **`Phase::Recorded(Outcome)` (`Dice::record`):** Unseal `sealed_seed` with
   `MasterKey::unseal_dice_seed`, evaluate `Expr::roll` deterministically
   through `SeededSource::new(seed)` (`evaluate_sealed`), and persist the
   complete `Outcome` (`Outcome::Rolled` or `Outcome::Failed { code, details }`).
   If the tenor crashes in `Phase::Accepted`, startup or retry unseals the same
   `sealed_seed` and computes the identical `Outcome` — no `Drawing` fence,
   worker takeover or `Interrupted` slot-burn is needed. `Dice::record` accepts
   idempotent retries with identical `Outcome` bytes and rejects differing bytes
   with `Refusal::Conflict`.
4. **`Phase::Published { outcome, publication }` (`Dice::publish`):** Sign the
   fixed result record with the World's `Purpose::Signing` key and publish it to
   the captured public repo or Space generation at `result_uri`. Persist
   `Publication { reference, signed_record }` and the publication receipt
   atomically. Return a terminal result from XRPC only once the receipt reaches
   `Phase::Published`; client timeouts return **pending** without cancelling
   evaluation or publication.

If signing, storage or Space publication fails after `Recorded`, retry publishing
the stored `Outcome` without re-evaluating. Audience deletion or incompatible
recovery blocks publication rather than falling back to the public repo.

### Sign and verify the whole result

Use one CID-first inline `atproto-attestation` signature from the World's
`keys::Purpose::Signing` key (never the owner's PLC rotation key) for both
public and private results. Private Space commits use deniable MACs, so an
inline World signature gives recipients portable proof of the World's roll
result — a deliberate trade-off for dice results only, while private prose keeps
Spaces' deniable authentication. Never publish private roll attestations to the
public repo.

Extend `at.motet.pilot.roll.result` so signed content fixes World, scene,
audience/Space identity, request `StrongRef`, author, optional opportunity and
`SlotKey`, `authority_revision`, recovery `Epoch`, `result_uri` key,
`GRAMMAR_VERSION`, canonical expression, `SEED_ALGORITHM_VERSION`, limits policy
version, and the exclusive rolled trace (`faces`, `kept` and `exploded` arrays of
equal length per group) or typed `Failure`. Never expose `sealed_seed` or raw
seed bytes in public or Space records: seeds exist only sealed under `MasterKey`
so pending crashes and migrations reproduce the single committed draw without
letting outsiders predict unrecorded rolls.

Extend `tenor::publication` with a dice intent ordered by a durable World event
sequence within `Epoch` rather than post admission `place` numbers.

At AppView ingestion, verify the record CID, inline signature, World signing-key
authorization (archiving resolved key evidence alongside the record so offline
`rebuild` needs no network and later key rotation does not invalidate old rolls),
repository provenance, opportunity match, and deterministic trace/total
arithmetic. Reject unknown `GRAMMAR_VERSION` or `SEED_ALGORITHM_VERSION` values
explicitly. Portable third-party PLC audit-history bundles remain post-First-World
work (stage 5).

### Limits and failures

Validate HTTP body and record sizes before `Dice::reserve`, and validate
opportunity expressions before `Dice::open`. Once a request is `Accepted`,
deterministic evaluation errors map via `tenor::dice::failure_code` to one
signed terminal `Failure` that keeps the restricted slot consumed:

- `Failure::InvalidNotation` (`RollError::Empty`, `RollError::Explode`, or
  invalid syntax);
- `Failure::Unsupported` (unknown grammar or seed algorithm version);
- `Failure::LimitsExceeded` (`RollError::TooManyValues`, `RollError::TooManySides`,
  or >64 groups / >1,000 total generated values across all groups);
- `Failure::ArithmeticOverflow` (`RollError::Overflow`);
- `Failure::EntropyBudgetExhausted` (`RollError::EntropyBudgetExhausted` when
  rejection sampling consumes all `Limits::entropy_words`, default `8_192`,
  without biased remainder fallback).

`RollError::SourceFailed` (such as exhausting all $2^{32}$ `ChaCha20` blocks)
maps to `None` as an infrastructure fault rather than a player `Failure`. A
consumed failed slot requires an explicit new GM opportunity/adjudication rather
than a silent retry.

### Retries, export and older-checkpoint recovery

Add AppView outbox support and session/service-authenticated status queries so
page reloads and retries resume the original `(rkey, cid, op_id)` rather than
generating a new request.

Planned World migration exports all opportunities, `SlotState`s, `Receipt`s
(re-wrapping any still-`Accepted` request's 32-byte seed for the destination
export key), `Publication`s and the current `Epoch` before the old tenor stops
taking writes, so every committed or accepted request finishes identically on
the new tenor.

When restoring from an **older** export, `Dice::recover(new_epoch)` requires
`new_epoch > self.epoch` and inspects every slot:

- Slots that were `SlotState::Open` in the older export (or lack a consistent
  nonempty `sealed_seed` receipt) freeze to `SlotState::RecoveryUnresolved`,
  because a roll may have been reserved and shown after the export checkpoint.
- Requests already `Phase::Accepted` in the export keep their `sealed_seed` and
  `SlotState::Reserved(key)` binding, so they still evaluate to the exact same
  deterministic `Outcome`.
- Surviving signed `roll.result` records reconciled from the World repo, Space
  repos or authorized AppView archive evidence fulfill their original slots
  without re-sampling; unrecoverable slots remain `RecoveryUnresolved` until a
  GM records an explicit adjudication.

## Implementation order

1. **Deterministic seeded roller and pure state machine (implemented):**
   `crates/dice` (`SeededSource`, fallible `Source`, RFC 8439 §2.3.2 vector,
   rejection-budget `Limits`), `crates/rules/src/dice.rs` (`Dice`,
   `Request.sealed_seed`, `Phase::{Accepted, Recorded, Published}`,
   `Dice::recover`), and `crates/tenor/src/{dice.rs,keys.rs}` (`draw_seed`,
   `MasterKey::{seal_dice_seed, unseal_dice_seed}`, `evaluate_sealed`).
2. **Durable shard issuance and signed publication:** add tenor XRPC methods,
   store keys, shard operations, `atproto-attestation` signing, dice publication
   intents, updated opportunity/request/result lexicons and `lexgen` output.
   Test concurrent slot races, pre-acceptance `draw_seed` error (no slot
   consumed), restart in `Phase::Accepted` producing identical bytes from
   `sealed_seed`, and tampered signatures/audiences.
3. **AppView ingestion, outbox and web journey:** archive and project verified
   signed rolls, add composer/pending/result UI, and run Playwright journeys
   covering lost responses, reloads, competing opportunity claims and private
   revocation (after [ADR 0022](0022-private-space-ingestion.md)).
4. **Owner export, migration and older-checkpoint recovery:** include dice state
   and re-wrapped pending seeds in encrypted World exports; test lossless move
   and older-export `SlotState::RecoveryUnresolved` freezing on isolated storage.
5. **Portable historical verification bundles (post-First-World):** package PLC
   key-interval history and checkpoints for offline third-party verification
   across key rotations.

## Rejected alternatives

- **Four-phase `Accepted -> Drawing(Fence) -> Recorded -> Published` with
  crash-burned `Failure::Interrupted` slots and `Dice::takeover()`:** an earlier
  draft drew directly from `OsSource` after acceptance, requiring a fenced
  `Drawing` claim and permanently burning the player's restricted action slot
  whenever the server crashed during `Drawing` or OS randomness failed after
  `Accepted`. Sealing a 32-byte seed before `Accepted` and evaluating
  deterministically via RFC 8439 `ChaCha20` (`SeededSource`) eliminates
  `Drawing`, `Fence`, `takeover()` and crash-burned slots while keeping a
  zero-dependency safe-Rust stream pinned to an RFC test vector.
- **Client rolls or optimistic totals:** let retries pick favorable outcomes and
  lack World authority.
- **Deduplicate by `OperationId` alone, or sample randomness inside replayed
  shard commands:** allows a new `OperationId` or log replay to reroll.
- **Return outcomes before repository/Space publication commits, or publish
  private roll proofs to the public repo.**
- **Commit-reveal, external randomness beacons or VRFs in First World:** add
  liveness and protocol complexity beyond First World's trust model;
  `SEED_ALGORITHM_VERSION` leaves room for verifiable randomness later.

## Owner decisions before acceptance

1. Approve GM-opened opportunities first, separate free-form cast rolls, and
   initial action/character-sheet reference shapes.
2. Approve runtime evaluation failures (`InvalidNotation`, `LimitsExceeded`,
   `ArithmeticOverflow`, `EntropyBudgetExhausted`) consuming their restricted
   slot while pre-acceptance `getrandom` errors fail retryably without consuming
   it.
3. Approve portable inline World signatures on private dice results while
   keeping Spaces' deniable MACs for private prose.
4. Confirm per-member roll rate/queue quotas and UI pending-poll timing.
5. Confirm older-export `RecoveryUnresolved` freezing and the GM adjudication
   workflow.

## Revisit when

Games need rule-driven opportunity opening, users require independently
verifiable randomness (such as drand or a VRF), or `atproto-attestation` changes
its signing format.
