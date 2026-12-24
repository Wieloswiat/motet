# Testing

Motet's correctness lives in a few promises: every consumer agrees on what a
World admitted, a replay gives back exactly what was acknowledged, nothing
unauthorised reaches a handler, projections rebuild from the archive. Tests
state those promises directly and try hard to break them. This document puts
[ADR 0005](adr/0005-testing.md) and [ADR 0011](adr/0011-flaky-tests-fail.md)
into practice.

## What a good test here looks like

- **A property, not an example of the implementation.** "Any delivery order
  shows the same scenes" rather than "`apply` inserts a row". If a test would
  pass for any implementation that compiles, or only restates the code, it
  doesn't belong.
- **Through the real boundary.** Service auth is tested with real keys and
  signatures; the XRPC dispatch order through a real router; the log against
  a real bucket; projections against real PostgreSQL.
- **Adversarial inputs from generators.** `proptest` explores orders,
  retries, failures and inputs; `motet-testkit` provides delivery orders and
  service fixtures so each crate doesn't reinvent them.
- **Mutation testing checks the tests.** `mutants` reports code that can
  change without any test noticing.

## Admitting a test

A test must be able to catch a bug that could really happen. Before you add
a test or an assertion, write down two things in its name or doc comment:

1. The property it protects: a promise that users, another part of Motet or
   an ADR relies on.
2. A plausible bug or mutation that makes it fail. For example: "if `apply`
   decided a retried operation again, the retry could get a different
   outcome".

If you can't name such a bug, don't add the test. Reviewers ask for both.

These tests are not admitted:

- **Source-text assertions**: reading a source file and checking that it
  contains a call, comment or declaration. Generated code also needs a
  consumer contract or semantic property, not snapshots of formatting.
- **Restated defaults and constants**: asserting that a constant or a default
  equals its literal. If other systems rely on the value, test the behaviour
  at that value instead.
- **Wiring**: asserting that a router has a route, that a struct has a field,
  or that one function calls another. Test what a caller sees through the
  wiring: `xrpc/tests/server.rs` sends requests through a real router and
  counts the handler calls.
- **Mock echoes**: telling a test double to return a value and asserting that
  the value comes back. A double may stand in for a boundary only when the
  assertion is about Motet's own decision. In `tenor/tests/admission.rs`, a
  fake repository stands in for the author's PDS, and the tests assert what
  the shard admits.
- **Tautologies**: assertions that pass for every implementation that
  compiles.

An exact expected value is fine when the value is the contract: the
canonical form of a dice expression, a wire format, the error variant that a
caller matches on.

## Property tests

Low-level code gets property tests: parsers, the rules' state machine,
ordering and merge logic, bounds arithmetic, access decisions. A property
test needs three things.

**Generators that cover the input domain.**

- Boundaries: generate the whole domain of the input type, not only what a
  well-behaved caller sends. Include zero, the maximum, empty input,
  duplicates, and timestamps in the past and in the future. If the code has a
  precondition, generate values on both sides of it, and check that the code
  refuses the wrong side.
- State: generate sequences of operations and apply them to the real
  implementation, as `rules/tests/world_properties.rs` does with commands.
- Order: generate delivery orders, retries, redelivery and interleavings.
  `motet-testkit::delivery` has the strategies.

**An oracle that is independent of the code under test.** Use one of these:

- a round trip: the canonical form of a dice expression parses back to the
  same expression;
- an invariant: every roll total falls inside the computed bounds;
- a metamorphic relation: any delivery order shows the same scenes;
- a small model in the test: `world_properties.rs` tracks the authority facts
  from the commands alone and checks each outcome against them.

Don't compute the expected value with the function under test, and don't
copy its algorithm into the test.

**Reproducible failures.** proptest shrinks a failure to a small case and
saves its seed. Integration-test sources use `*.proptest-regressions` files
beside the test; unit tests use the crate's `proptest-regressions/` directory.
Commit these files. proptest replays the saved cases first on every run.
For sources under `tests/`, the default `SourceParallel` policy reports that
it cannot find `lib.rs` or `main.rs`, then uses the beside-source fallback.
That warning does not disable saving or replay.

**Case counts.** Each suite sets its default with
`ProptestConfig::with_cases(n)`. If `PROPTEST_CASES` is set, it replaces that
default for every `proptest!` test. `nix flake check` sets it to 256, so every
property runs 256 cases there, with a new random seed each time. `soak` runs
the default suites in release mode with 20000 cases, or the number you give
it. To explore just one property without increasing the cost of the slower
suites, use a nextest filter. For example:

```sh
PROPTEST_CASES=10000 cargo nextest run -p motet-rules -E 'test(=a_reader_sees_only_the_exact_admitted_text)'
```

### TypeScript properties

Use [fast-check](https://github.com/dubzzz/fast-check) with Vitest for pure
TypeScript logic. Generate inputs at boundaries and assert a mathematical,
domain or metamorphic property. Do not copy the implementation into an oracle.
The design package checks contrast symmetry, bounds and reference values.
The web app also checks PLC genesis keys: fast-check generates compressed
points for both supported curves, and Node's OpenSSL decoder supplies the
expected verdict. A malformed key must not reach the signing callback. The
browser tests still exercise the real WebCrypto signer.

Normal runs vary the seed. On failure, retain the reported seed and shrink
path so the smallest counterexample can be replayed. Mutation runs use a
fixed seed: each mutant must face the same inputs. Do not use only a fixed
seed in ordinary CI or add generators to a test that merely echoes its input.

The design suite runs 500 cases per property. To replay one failing case:

```sh
FC_SEED=<seed> FC_PATH='<shrink path>' pnpm --filter @motet/design exec vitest run src/contrast.test.ts -t '<test name>'
```

Unset both variables for ordinary runs. The mutation script pins `FC_SEED`
only for its own process.

### Web testing layers

Follow the [Svelte testing guidance](https://svelte.dev/docs/svelte/testing)
and [Sveltest's setup](https://sveltest.dev/docs/getting-started), with this
document's stricter test-admission rules:

- **Vitest Node tests:** pure functions and server boundaries. Use real
  `Request`, `Response` and `FormData` values. Do not mock a module merely to
  assert that its configured return value came back.
- **Vitest Browser Mode:** Svelte components in real Chromium through
  `vitest-browser-svelte`. Use accessible roles, real keyboard/pointer input,
  awaited assertions and automatic cleanup. Keep client and server test
  projects separate.
- **Playwright:** complete journeys against a production build, including
  CSP, hydration and visible behavior. Assert computed appearance when
  appearance is the requirement, not `data-theme` or generated class names.
  A passing component test does not establish full-page integration.

Home, search, sign-in, characters, World setup and scene journeys use the
AppView. Sample screens stay under `/design`. Loading a demo under the
production Content Security Policy does not test authentication or play.
Playwright exercises those behaviors against the local HTTPS stack.

`admin.e2e.ts` needs a separate, disposable, invite-only local PDS and a
local operator. It runs only with `MOTET_E2E_ADMIN=enabled`. Never supply
live operator credentials or collect traces, screenshots or video of invite
codes.

## Regression tests

A bug fix comes with a test that fails without the fix. The test states the
observable behaviour that the bug broke: what a reader saw, what a replay
returned, what a caller was allowed to do. It doesn't pin the line that
changed.

If a property test could have found the bug, widen its generator so that it
finds it. The saved seed then keeps the case. Add an example test only when
the case is worth reading on its own. A bug that can't come back, such as a
typo in a log message, needs no test.

## Suites

| Suite       | Runs                                                                                 | Needs                                            |
| ----------- | ------------------------------------------------------------------------------------ | ------------------------------------------------ |
| default     | `tests`; every change; `nix flake check`                                             | nothing                                          |
| integration | `tests-integration`; `devenv test`; CI                                               | `devenv up` (PostgreSQL, S3)                     |
| network     | `network-smoke`; `devenv test`; CI                                                   | `devenv up` (PLC, relay, Tap, Rust PDS, AppView) |
| web         | `pnpm test` (vitest in Chromium), `pnpm test:e2e` (Playwright on a production build) | Chromium (the dev shell provides it)             |
| soak        | `soak [cases]`                                                                       | nothing; slow                                    |
| mutation    | `mutants` (Rust), `mutants-web` (TypeScript/Svelte); weekly in CI                    | Chromium for browser mutations                   |

Integration tests are ordinary `#[test]`s marked
`#[ignore = "integration: …"]`, so `cargo test` stays fast and a missing
service is a skip with a reason, never a pass. Their names start with
`fault_` when they inject faults; those run one at a time
(`.config/nextest.toml`).

nextest runs every Rust suite, in `tests`, `tests-integration`, `soak`,
`mutants`, `coverage` and `nix flake check`. Its profiles are in
`.config/nextest.toml`.

### Isolated members play in Chromium

`tests-integration` leaves members play off. `tests-members-world` covers
creation only. For the enabled reader and author journeys, use the same local
`.test` HTTPS origins as the [local network](local-network.md) in a disposable,
network-isolated stack with fresh state. Do not aim this command at a live
service. Stop any web preview on port 4174; Playwright starts its own.

- Start the matching AppView and tenor on loopback with
  `MOTET_MEMBERS_PLAY=true`. Apply the AppView migrations and set
  `MOTET_APPVIEW_PRIVATE_CONSENT_PDS=https://pds.motet.test` and
  `MOTET_APPVIEW_REQUEST_TIMEOUT_SECS=70`. Set
  `MOTET_TENOR_MEMBERS_WORLD_WRITES=true` on tenor for fixture creation.
- Give AppView a separate, restricted S3 bucket and an archive configuration
  file. The stock `devenv` SeaweedFS principal has access to every bucket on
  that instance. Use a separate loopback S3 instance, or replace its policy
  in the isolated stack with bucket-specific public archive, tenor and
  protected archive principals. For SeaweedFS, provision the buckets via its
  local admin shell and scope the three identities with `Read:<bucket>`,
  `List:<bucket>` and `Write:<bucket>`; do not retain the default `Admin`
  identity on the restricted store. Verify separate principals cannot read
  or write the protected bucket.
- Use an absolute path for `MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG` in both
  AppView and the test shell. The JSON names `endpoint` (pathless loopback),
  `bucket`, `accessKeyId`, `secretAccessKey`, `region`, `masterKeyFile` and
  `namespaceFile`. Set `allowHttp: true` only for local HTTP. Use two
  independently generated 32-byte raw keys; keep them and the JSON at mode
  `0600`, outside Git. Give the test shell the same `MOTET_APPVIEW_S3_ACCESS_KEY`,
  `MOTET_APPVIEW_S3_SECRET_KEY`, `MOTET_TENOR_S3_ACCESS_KEY` and
  `MOTET_TENOR_S3_SECRET_KEY` as the services. The launcher checks local DNS,
  a signed S3 listing as the protected principal, and a 403 for the public
  and tenor principals.

Playwright still starts and owns the preview on port 4174. Before running any
browser case it also fetches the public sign-in page once over trusted
`motet.test` HTTPS without cookies or redirects and checks for the Motet signup
form. A ready local socket is not enough if the HTTPS proxy points elsewhere.
The browser still checks actual navigation and OAuth; its first sign-in failure
records only HTTP status, elapsed time, and an allowlisted error category.

With those services running:

```sh
export MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG=/absolute/path/to/local-archive.json
devenv shell -- tests-members-play
```

The command enables both browser cases, runs them serially, and checks the
actual authenticated AppView status, including writer availability. Each case
signs up two disposable users at the local PDS. The owner creates the World,
checks the backup and invites the second player by verified handle. That
player chooses the invitation from their hosted World list and accepts in
the browser, then separately approves reading. The posting case requires
another approval before the player can write. A second account reads the
admitted place, post and World roll through protected storage. No test API
or seed keys are required. Fault-injection checks run separately.

Keep traces, screenshots and video off for these two cases. On failure the
launcher prints the test stage and allowlisted HTTP status, code and directory
state, not URLs, IDs or prose. Raw Playwright output is private scratch and
removed on exit; do not publish service logs or OAuth state. Running the cases
with an ordinary verbose reporter bypasses this redaction.

## Flaky tests

The `ci` profile retries a failed test once. The retry shows whether the
failure repeats. A test that passes only on its retry is flaky, and it fails
the run ([ADR 0011](adr/0011-flaky-tests-fail.md)); `junit.xml` marks it
flaky. The integration profile doesn't retry.

A flaky test is a bug, in the test or in the code. Fix the cause. Don't add
retries, sleeps or longer timeouts to make it pass, and don't skip or
quarantine tests to get a green run. To reproduce an intermittent failure,
run the test many times without retries:
`cargo nextest run --stress-count 100 <test name>`.

## Mutation testing

`mutants` runs cargo-mutants with nextest. cargo-mutants changes the code one
mutation at a time, for example by replacing an operator or a return value,
and runs the tests against each change. A mutant that no test catches has
survived.

The weekly Scheduled workflow runs it on the core crates (`motet-dice`,
`motet-rules`, `motet-log`, `motet-xrpc` and `motet-spaces`) with the default
suites. It keeps `mutants.out/` as an artifact, where `missed.txt` lists the
survivors. A survivor or a timeout fails the job. Locally,
`mutants --in-diff <file>` tests only the mutants in the code that a diff
changes.

Triage every survivor:

1. If a bug could hide there, add or strengthen a test that states a property
   and fails on the mutant.
2. If the mutant is equivalent, because the program behaves the same and no
   test can tell, add it to `exclude_re` in `.cargo/mutants.toml` with the
   reason.
3. If the code has no observable effect, delete it.

Do not use a mutation percentage as a quality claim. A high score can reward
tests that pin implementation details. The evidence is the list of survivors
and the reasoning or behavior test for each.

### TypeScript and Svelte mutations

`mutants-web` runs `pnpm test:mutation` across `@motet/design` and `@motet/web`
with `FC_SEED` pinned so every mutant faces identical `fast-check` inputs,
writing HTML and JSON reports under `reports/mutation/`. Each run is gated by
`tools/check-mutation-report.mjs`, which accepts only `Killed`, `CompileError`
and documented `Ignored` mutants, rejects `Survived`, `NoCoverage`, `Timeout`
and `RuntimeError` (which Stryker's percentage score can otherwise hide), and
requires at least one `Killed` mutant.

`@motet/design` and `@motet/web`'s `stryker.config.mjs` use
`@stryker-mutator/vitest-runner` in Node (`perTest` coverage) to mutate owned
TypeScript logic: `packages/design/src`, plus `apps/web`'s
`src/lib/plc/repository-key.ts`, `src/lib/plc/index.ts`,
`src/lib/owner-key/index.ts`, `src/routes/w/*/play/records.ts` and
`src/routes/world-target.ts`.

Because `@stryker-mutator/vitest-runner` does not support Vitest Browser Mode,
`@motet/web` also runs `stryker.browser.config.mjs` through Stryker's command
runner (`vitest run --project client --bail 1`) to mutate `ThemeSwitch.svelte`'s
stateful selection and change handler in real Chromium, using a 1-second
paint-polling budget so broken handlers report `Killed` instead of timing out.

Mutate only owned production code, never generated files, tests or vendored
dependencies. Triage survivors with the same rules as Rust: strengthen a
behavior or property test, record a narrow equivalent-mutant exclusion with its
reason, or delete dead code.

## Formal proofs

The `proofs` devenv command and CI job run Kani harnesses against the production
`spaces::serving::decide` function ([ADR 0023](adr/0023-kani-proofs.md)). The
loop-free function has no unwinding bound: harnesses quantify over full `u64`
domains for clocks and freshness bounds, checking revocation refusal,
future-clock rejection and the inclusive freshness deadline under CBMC. This is
partial correctness of `decide` alone; it does not show that callers supply
monotonic clocks or guard every private route. The command verifies all four
named results in `target/kani/proofs.json`.

Every Kani harness must:

1. Verify the production function directly, never a copied model.
2. State preconditions, overflow and target assumptions, and unwinding bounds if
   loops exist.
3. Pin verifier tools through Nix (`nix/pkgs/kani.nix`) and fail `proofs` on
   any unproved or missing harness.
4. Keep property and boundary tests alongside the proof: formal checks do not
   cover real network, PostgreSQL, S3, browser or operating-system behavior.

The CI `proofs` job reports failures, while image publication depends only on
`checks` and `gate` so nightly-compiler or CBMC packaging churn never blocks
releases. Never suppress a failing harness to make `proofs` look green, and do
not attempt formal proofs of async services.

Creusot was evaluated earlier on `decide` in an out-of-workspace pilot and then
dropped ([ADR 0023](adr/0023-kani-proofs.md)): it required a duplicate scratch
crate, Why3/SMT solver plumbing and a second pinned nightly toolchain to prove
the same arithmetic Kani checks directly on production `motet-spaces` code.

## Acceptance tests

These rows identify coverage and gaps, not which tests passed in a given
run. Rust paths are relative to `crates/`; browser journeys live in
`apps/web/e2e/` and web unit and component tests under `apps/web/src/`.

| Test                                                                                                                                                               | Status                                                                                                                                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Two consumers, different cross-repo orders, same posts in the same order                                                                                           | `rules/tests/view_convergence.rs`: checks the admitted text after each delivery, including revision zero; public AppView admission and rebuild: `appview/tests/public_reads.rs`                                 |
| Remove a player while their post is in flight                                                                                                                      | `acceptance/tests/removal_in_flight.rs`; removal during read-back: `tenor/tests/admission_service.rs` (public), `tenor/tests/fixtures/private_admission.rs` (private).                                          |
| Stop the tenor while players post, then restart                                                                                                                    | Replay and publication: `tenor/tests/shard.rs`, `tenor/tests/publication.rs`; outbox ordering and lost-response recovery: `appview/tests/post_writes.rs`                                                        |
| Admission for a post whose PDS write fails                                                                                                                         | `tenor/tests/admission.rs`, `tenor/tests/admission_service.rs`, `appview/tests/post_writes.rs`                                                                                                                  |
| Edit after leaving the cast                                                                                                                                        | Rules: `rules/tests/world_properties.rs`                                                                                                                                                                        |
| Delete and recreate byte for byte                                                                                                                                  | `tenor/tests/publication.rs`: the deletion publishes a closing and the recreation gets its own admission; `appview/tests/public_reads.rs`: the closed place stays absent                                        |
| Author deletion hides all earlier versions, including an edited pin, before any World closing                                                                      | `appview/tests/public_reads.rs`: out-of-order delivery, exact versions and replay. Identical recreation still needs a closing to retire its old admission.                                                      |
| Only the author can withdraw the current public post. A lost reply is not confirmation, and later places keep their numbers.                                       | `appview/src/writes/delete_post.rs`, `appview/src/auth/pds/records.rs`, `delete-post.e2e.ts`: stale CID, cancellation, PDS record, exact version and another reader’s scene.                                    |
| A restricted World hides scene lists, posts and exact versions even after a public projection rebuild                                                              | `appview/tests/public_reads/cutoff.rs`: separate read cutoff, metadata, another World, historical CIDs. Fixture only; no owner switch.                                                                          |
| Two edits out of order become a conflict                                                                                                                           | To do (outbox)                                                                                                                                                                                                  |
| First private post during a 24-hour notification outage                                                                                                            | To do (Spaces reconciliation)                                                                                                                                                                                   |
| Former member deletes a private post                                                                                                                               | To do (Spaces reconciliation)                                                                                                                                                                                   |
| Typst emits hostile markup or malformed vector data                                                                                                                | `render/tests/worker.rs`, `prose-preview.test.ts`, `ProsePreview.svelte.test.ts`: restricted process, bounded inert prose, stale output discarded. Vector client not wired.                                     |
| Restore from an export after readers saw lost admissions                                                                                                           | To do                                                                                                                                                                                                           |
| Remove a member, then rebuild                                                                                                                                      | To do                                                                                                                                                                                                           |
| Two clients edit a private record on the hosted PDS                                                                                                                | Conditional World writes: `tenor/tests/world_spaces.rs`. Personal PDS boundary waits on upstream `atproto-crates` Space swap preconditions                                                                      |
| Publication timeout while another client edits                                                                                                                     | To do (outbox)                                                                                                                                                                                                  |
| Use a fresh member service token after their role is removed                                                                                                       | `tenor/tests/world_service_auth.rs`; AppView reports a removed member's explicit refusal in `appview/tests/post_writes.rs`                                                                                      |
| Many requests for one restricted roll slot                                                                                                                         | Seeded RFC 8439 `ChaCha20` roller and pure `sealed_seed` slot core: `dice/tests/properties.rs`, `rules/tests/dice_properties.rs`, `tenor::dice::tests`. Live XRPC issuance to do                                |
| Racing submissions and replay publish one World roll for the exact post. An edit or recreation cannot reroll it.                                                   | `tenor/tests/publication.rs::racing_requests_and_replay_publish_the_one_committed_roll`; private publication to the original Space and forged results: `tenor/tests/fixtures/private_admission.rs`.             |
| Only one visible placement can show a matching World roll. Invalid totals, withdrawn or withheld results and conflicting placements stay hidden.                   | `lexicons/tests/scene_roll.rs`, `appview/tests/public_reads.rs`, `appview/src/private_spaces/scene.rs`, `records.test.ts`, `lib/member-play/page.test.ts`: cursor conflicts, deletion and withheld places.      |
| Public and private retries keep the original roll request. Readers see the World’s result alongside the admitted text.                                             | `scene-controls.svelte.test.ts`, `MemberPostControls.svelte.test.ts`, `campaign.e2e.ts`, `member-post.e2e.ts` (opt-in). These are scene rolls, not restricted slots or portable private signatures.             |
| Return a roll, lose the client, migrate                                                                                                                            | To do                                                                                                                                                                                                           |
| Restore an export older than a completed roll                                                                                                                      | Pure `recover` freeze of pre-checkpoint `Open` slots while preserving `Accepted` seeded requests: `rules/tests/dice_properties.rs`. Export and recovery to do                                                   |
| Recover a private scene with former members' posts                                                                                                                 | To do                                                                                                                                                                                                           |
| Recover with the old tenor and an author's PDS gone                                                                                                                | To do                                                                                                                                                                                                           |
| Rebuild with no network after compaction and erasure                                                                                                               | `appview/tests/rebuild.rs`, `appview/tests/public_reads.rs`: public rebuild and incomplete-batch restart. Compaction and erasure to do                                                                          |
| Tap acknowledges only archived and projected batches, including live and backfill records                                                                          | `appview/tests/tap.rs` (PostgreSQL and S3)                                                                                                                                                                      |
| Redelivery after an ingest-before-ack crash leaves projected records and versions unchanged                                                                        | `appview/tests/tap.rs` (PostgreSQL and S3)                                                                                                                                                                      |
| Tap identity changes update both handles and account status before acknowledgement                                                                                 | `appview/tests/tap.rs` (PostgreSQL and S3)                                                                                                                                                                      |
| With full-network tracking off, Tap discovers public players and Worlds from exact signals; a failed crawl does not block the rest                                 | `nix/patches/indigo-signal-collections.patch`: Tap firehose and crawler tests                                                                                                                                   |
| Tap catches later hosted edits, deletions and handle changes without trusting incomplete snapshots or overwriting newer relay state                                | `nix/patches/indigo-hosted-sync.patch`: `go test -run '^TestHosted' ./cmd/tap` in the Indigo build. Signed repos, bounded pagination, page retries and isolated repo failures.                                  |
| Public scenes show only exact World-authored admissions, in place order, even when deliveries arrive out of order                                                  | `appview/tests/public_reads.rs` (PostgreSQL and S3)                                                                                                                                                             |
| Search lists only visible public Worlds. Only the player sees their list of public participation, based on admitted posts, not cast entries or unadmitted edits.   | `appview/tests/public_reads/directory.rs`, `world-target.test.ts`, `home.svelte.test.ts`, `screens.e2e.ts`: literal search, missing or moved handles, account isolation, deletion and restrictions.             |
| Public scene and admitted-post queries page without skipping places and refuse invalid bounds                                                                      | `appview/tests/public_reads.rs` (PostgreSQL and S3)                                                                                                                                                             |
| Stop the API and the indexer                                                                                                                                       | To do                                                                                                                                                                                                           |
| Revoke Alice while Bob keeps the credential alive                                                                                                                  | `appview::private_spaces::credential::reader_tests` (PostgreSQL and S3): Alice loses queued output and cannot inspect the scene; Bob still reads. Request-local, not a public route or shared invalidation.     |
| Private scenes stage only exact live World admissions, in place order                                                                                              | Same joined test: ambiguous and unadmitted posts stay hidden; closings and removals cannot restore prose; a cross-Space locator fails; archive replay preserves the page.                                       |
| An empty private scene page requires the current verified World head and a live scene, not a missing or outdated projection                                        | `appview::private_spaces::credential::reader_tests::only_current_verified_empty_world_is_serviceable` (PostgreSQL and S3): missing and removed scenes are unavailable; an advance is stale or nonempty.         |
| A private page keeps its selected places and exact retained pins while it refreshes their author repos                                                             | `appview::projection::private_scene::tests` (PostgreSQL and S3): unresolved prefix, same-head retention, scoped changes, observed removal, and a duplicate before the cursor.                                   |
| Change a cast role after a lore subtree exists                                                                                                                     | To do                                                                                                                                                                                                           |
| The same CID in two Spaces                                                                                                                                         | Types keep Space identity in references (`spaces`); the AppView output boundary releases bytes only for the exact reader and Space generation (`appview/tests/private_access.rs`). End to end to do             |
| Report a GM who can read the GM Space                                                                                                                              | To do                                                                                                                                                                                                           |
| Search with matching private documents                                                                                                                             | To do                                                                                                                                                                                                           |
| A second writer against the same bucket                                                                                                                            | `log/tests/fencing.rs`: takeover and bounded listing; `log/tests/reconciliation.rs`: lost responses; `tenor/tests/shard.rs`: log CAS and caught state-read fencing, with no stale acknowledgements.             |
| A World's genesis lists the owner's rotation key first, the tenor's only by opt-in, and is accepted only signed by the owner                                       | `tenor/tests/identity.rs`: owner priority and compact low-S P-256 signatures over the reserved signing bytes                                                                                                    |
| Reservation retries recover the original; a new owner draft supersedes the old, while another owner cannot take its handle                                         | `tenor/tests/identity.rs`: exact retry, changed input, supersession and invalidated keys                                                                                                                        |
| Browser owner keys produce independently verified low-S signatures and encrypted backups reject tampering or a different World                                     | `apps/web/src/lib/owner-key/owner-key.svelte.test.ts`; re-import and request secrecy: `apps/web/e2e/journey.e2e.ts`                                                                                             |
| The browser refuses a substituted genesis before signing and derives the World's DID from the signed operation                                                     | `apps/web/src/lib/plc/plc.svelte.test.ts`: substitutions and Rust PLC fixture; `genesis-key.test.ts`: generated keys checked against OpenSSL before signing                                                     |
| Lost World reservations retry with the same operation; after reload the same owner starts a new draft for the same handle                                          | `appview/tests/live_journey.rs`, `apps/web/e2e/journey.e2e.ts`: same reservation on retry and fresh attempt after reload                                                                                        |
| Public World setup waits for the owner to confirm saving the key file and passphrase. After a lost reply the browser resends the same signed request.              | `journey.e2e.ts`, `journey-support.ts`: `StartWorld` requires confirmation before publication and opens the DID in the backup after retry.                                                                      |
| Public play need not wait for backup verification. Only the matching key clears the owner’s reminder.                                                              | `creation.svelte.test.ts`, `journey.e2e.ts`: delayed projection, verification on the receipt or World page, wrong file or passphrase, unavailable storage and separate owners.                                  |
| Service-auth audiences bind World creation to the tenor and admissions to the named World                                                                          | `tenor/tests/identity.rs`, `tenor/tests/admission_service.rs`, `tenor/tests/world_service_auth.rs`                                                                                                              |
| A new World handle fits the tenor's DNS and TLS wildcard: one label before a configured suffix                                                                     | `tenor/tests/identity.rs`: reject sibling domains and nested subdomains at reservation                                                                                                                          |
| Invited private play requires an active account on the configured host. A DID claim, role or generic Space write cannot bypass that check.                         | `tenor/tests/fixtures/invited.rs`, `tenor/src/spaces/http/invited_tests.rs`: creation, acceptance, private writes, delegation, credential mint and use, moved accounts, redirects and rate limits.              |
| A shard with protected Worlds cannot restart in public-only mode. Disabling play stops private admission before fetching an author post.                           | `tenor/src/config.rs`, `tenor/tests/fixtures/private_admission.rs`: replay, disabled admission and re-enabled access.                                                                                           |
| Protected Spaces refuse new sync callbacks and discard old queued updates without blocking revocations.                                                            | `tenor/src/spaces/http/invited_tests.rs`, `tenor/src/spaces/notify_tests.rs`: registration refusal and removal of pending notices.                                                                              |
| An opted-in fresh members-only World cannot finish through the public route; its owner can return and open a private scene.                                        | `tenor/tests/identity.rs`: signed reserve/finish and owner return, method mix-ups, real shard replay, default-off measures, and unchanged public repo and firehose.                                             |
| A members-only World draft cannot submit a changed genesis or lose an uncertain finish when another AppView cancels or sweeps drafts.                              | `appview/src/writes/world/creation/tests.rs`: pinned ATProto signature checks and independently connected PostgreSQL workers.                                                                                   |
| An owner verifies the backup before World-specific approval, then explicitly finishes and reopens the same members-only World.                                     | `apps/web/e2e/members-world.e2e.ts`: hosted consent and denial, download and re-import, unsaved-key reload, live member entry, and no public fallback. Fault mode checks exact retry after a lost tenor reply.  |
| A replacement session can recover a completed members-only receipt without taking over the original draft or finish.                                               | `appview/src/writes/world/creation/tests.rs`: PostgreSQL checks the same-owner, original provider and authority, exact phase, and unchanged original-session binding.                                           |
| A lost creation session cannot trap its owner in setup. Setting the request aside preserves its reference and never finishes or discards it.                       | `creation.svelte.test.ts`: unreachable request, later check and recoverable staged approval.                                                                                                                    |
| The tenor's public DID document identifies its configured service, not an attacker-supplied Host                                                                   | `tenor/tests/identity.rs`                                                                                                                                                                                       |
| Historical members-only World creation receipts bind the original owner and exact signed intent, without resuming creation                                         | `tenor/tests/fixtures/members_receipt.rs`: signed service tokens, durable intent and receipt across reopen, uniform misses, and no new shard state.                                                             |
| A World repo built by random writes verifies against its signing key, and replaying its firehose gives the same records                                            | `tenor/tests/repo.rs`, `tenor::sync::tests`                                                                                                                                                                     |
| A firehose subscribed at an empty head or current head receives the next event; future cursors are rejected                                                        | `tenor::sync::tests`                                                                                                                                                                                            |
| A deleted record's sync proof verifies its absence                                                                                                                 | `tenor::sync::tests`                                                                                                                                                                                            |
| A sealed World key or dice seed opens only for its World and purpose or request, under its master key                                                              | `tenor/tests/keys.rs`                                                                                                                                                                                           |
| Signed service tokens preserve verified claims, and resolver outages cannot authenticate or consume them                                                           | `xrpc/tests/service_auth.rs`: signed lifetime and identifiers, 503 on outage and successful retry after recovery                                                                                                |
| A warm protected record read still denies a removed holder and serves other current holders                                                                        | `tenor/tests/space_http.rs`: signed reads before and after membership removal with checkpointed S3-backed state                                                                                                 |
| Protocol revocation notices revoke only the named Space credentials                                                                                                | `tenor/tests/space_http.rs`                                                                                                                                                                                     |
| Space records page across collections; each oplog page authenticates the current commit; old URI params are refused                                                | `tenor/tests/space_http.rs`                                                                                                                                                                                     |
| Single-collection credential pages seek beyond deleted cursors without scanning earlier records, and only release to the current authorized member and app         | `tenor/tests/space_http.rs`                                                                                                                                                                                     |
| Percent-encoded private XRPC methods keep no-store on early refusals without changing public caching or breaking Space MACs                                        | `tenor/tests/limits.rs`, `tenor/tests/space_http.rs`, `tenor/tests/identity.rs`                                                                                                                                 |
| Fresh members-only World scene creation stays out of the public repo and firehose, including retries, and rolls back on audit failure                              | `tenor/tests/scenes.rs`: signed members can discover and read the private scene until ejection; raw public mutations and public-author admission are refused.                                                   |
| Private scene opens keep the exact retry in the original session, enforce per-cookie bounds across AppViews, and reject mismatched private receipts.               | `appview/src/writes/world/members_scene/tests.rs`: separate PostgreSQL pools, expiry, and malformed or public record references.                                                                                |
| The internal cutoff freezes new decisions in an existing public World, but its decided admissions and closings still publish exactly once                          | `tenor/tests/scenes.rs` (cutoff): signed owner, exact receipts, restart, failed audit, in-flight readback, public firehose horizon. No completed switch.                                                        |
| A private scene's admission never publishes publicly, and a scene with no known audience publishes nowhere                                                         | `tenor/tests/publication.rs`                                                                                                                                                                                    |
| Lexicon references resolve through nested arrays, union members, RPC bodies and Space collections                                                                  | `lexgen/tests/references.rs`                                                                                                                                                                                    |
| Choose themes by keyboard and pointer; rendered text stays legible and nested theme scopes stay isolated                                                           | `apps/web/src/lib/components/ThemeSwitch.svelte.test.ts`, `apps/web/e2e/design.e2e.ts`                                                                                                                          |
| The design page hydrates and changes its painted theme under the production Content Security Policy                                                                | `apps/web/e2e/design.e2e.ts`                                                                                                                                                                                    |
| Sample inbox, profiles and Worlds stay under `/design`; the gallery loads under the production Content Security Policy and paints World art                        | `apps/web/e2e/screens.e2e.ts`: former public demo paths return 404.                                                                                                                                             |
| A handle reserved by the operator cannot be claimed at signup or by renaming another account                                                                       | `network-smoke` (`nix/network-smoke.py`, needs `devenv up`)                                                                                                                                                     |
| Two Rust PDS accounts deliver their exact pilot profile versions through relay, Tap and the AppView                                                                | `network-smoke` (`nix/network-smoke.py`, needs `devenv up`)                                                                                                                                                     |
| Read the current public `org.atgrp.about` for a Motet World, not an unrelated group or a newly private profile; preserve visibility on replay                      | `appview/tests/public_space.rs` (PostgreSQL and the in-process tenor)                                                                                                                                           |
| Tap deactivation hides a World and stops public Space polls even with a cached credential, including after rebuild                                                 | `appview/tests/public_space.rs`                                                                                                                                                                                 |
| A legacy World cannot publish beta authority records using a generic wildcard write                                                                                | `tenor/tests/world_service_auth.rs`                                                                                                                                                                             |
| A released beta JS client can delegate, sign a credential-bound request and verify a private STAR archive                                                          | [`spaces-interop`](../crates/tenor/tests/fixtures/spaces-beta/README.md); does not require public accounts                                                                                                      |
| Correctly addressed missing Space repos and objects differ from a bad signature audience                                                                           | `tenor/tests/space_http.rs`                                                                                                                                                                                     |
| Distinguish baseline Space policies with the same short name and preserve an unknown group policy on round trip                                                    | `lexicons/tests/group_policy.rs`                                                                                                                                                                                |
| Create a World with a complete opensocial creation set, then reopen the shard                                                                                      | `tenor/tests/world_spaces.rs`, `tenor/tests/identity.rs`: public declaration and named profile, private visibility, owner-key signature and replay                                                              |
| Persist full Space set-hash state, paginate one atomic batch and reject partial failed writes                                                                      | `tenor/tests/space_storage.rs`                                                                                                                                                                                  |
| Replayed pre-upgrade Space state is addressable by the new URI without rewriting record values                                                                     | `tenor/tests/space_upgrade.rs`                                                                                                                                                                                  |
| Refuse non-writer notifications; deduplicate writes across replay; notify syncers when a tracked writer loses write access                                         | `tenor::spaces::notify::tests`                                                                                                                                                                                  |
| A lapsed syncer gets one reliable expiry notice and learns of deletion. A stale refusal cannot cancel a renewal or notify a legacy replacement Space               | `tenor::spaces::notify::tests`                                                                                                                                                                                  |
| Retired Space keys stay unavailable after shard recovery, old grants stay invalid, and built-in `self` Spaces cannot be deleted                                    | `tenor/tests/world_spaces.rs`, `tenor/tests/space_http.rs`                                                                                                                                                      |
| A removed writer appears in `listWriters` catch-up until a newer authorized write; a duplicate cannot put it back                                                  | `tenor::spaces::notify::tests`                                                                                                                                                                                  |
| AppView obtains a client-attested sync credential only through a consented member session, for one hosted Space                                                    | `appview::private_spaces::credential::tests` checks member, app, Space and holder binding. `member-play.e2e.ts` exercises the opt-in reader and refuses a different session.                                    |
| New sync registrations require a callback challenge after authorization; renewal does not, and access denial withdraws the pair                                    | `tenor/tests/space_credentials.rs`                                                                                                                                                                              |
| A client's credential and KEM share authenticate the World's exact STAR records, never another Space                                                               | `tenor/tests/space_credentials.rs`: tag-based signature and MAC selection. `tenor/tests/space_http.rs`: independent `verify_repo_star_full`, forged/revoked/wrong-Space refusals                                |
| AppView returns private snapshot bytes only for a complete authenticated members-scene repo within its limits                                                      | `appview::private_spaces::snapshot::tests`: signed complete archive, tampered or missing terminal, wrong audience, role and schema, bounded count and bytes. No storage or reader output.                       |
| The projection applies only the next canonical archive position; a delayed or duplicate apply cannot move the watermark                                            | `appview/tests/rebuild.rs`: competing indexers, rejected stale and skipped batches, restart and V1 replay (PostgreSQL and S3)                                                                                   |
| Private archive replay authenticates each scoped change without reading old payloads; a retry cannot rehydrate a missing key                                       | `appview::archive::private::tests`: mixed V1/V2 replay; missing evidence, store, or master; same-CID isolation and reappearance; stale generation; lost PUT replies and fenced writers (PostgreSQL and S3)      |
| Keep pending prose out of storage; retain the exact admitted body once                                                                                             | `appview::archive::private::tests::selective` (signed STAR, PostgreSQL and S3): same-head admission, mixed replay, append uncertainty, missing-pin and key failures, legacy and scope isolation.                |
| A World admits a private player version only after checking its record MAC and current actor, and never publishes it to the public repo                            | `tenor/tests/scenes.rs` (`fixtures/private_admission.rs`): signed HTTP round trip, concurrent admission, and cancellation/restart retry; not a reference PDS test                                               |
| Acknowledged private publication is already in its exact World Space before a background pass                                                                      | `tenor/tests/scenes.rs`: signed completion, untouched and blocked work, recovery, corrupt receipt, and corruption log redaction; `tenor/tests/admission_service.rs`: public omission.                           |
| AppView-session XRPC methods reject account, service and Space credentials; cookie responses and preflights cannot use wildcard CORS                               | `xrpc::tests::session_methods_exclude_every_other_credential`, `xrpc/tests/server.rs`, `xrpc/tests/space_auth.rs`                                                                                               |
| Undeclared XRPC methods and wrong verbs never authenticate or poll bodies; verifiers receive the original HTTP context                                             | `xrpc/tests/server.rs`: dispatch order, HTTP-bound credentials, ordered decoded arrays, preflight Origin and Vary. `xrpc::tests::service_tokens_open_only_their_own_method`: method isolation.                  |
| Current role grants, assignable roles and grant ceilings constrain World writes                                                                                    | `tenor/tests/world_service_auth.rs`: collection/action grants, confined Space grants and membership or permission escalation refusals                                                                           |
| A World write and its member-attributed audit either both persist or neither does                                                                                  | `tenor/tests/world_service_auth.rs`, `tenor/tests/scenes.rs`, `tenor/tests/admission_service.rs`: audit-failure rollback and replay                                                                             |
| A service-auth member obtains a Space delegation only with current whole-Space read permission                                                                     | `tenor/tests/world_service_auth.rs`, `tenor/tests/space_http.rs`: current grants, member origin, legacy refusals and revocation                                                                                 |
| World service tokens bind the verified issuer, audience and exact XRPC method                                                                                      | `tenor/tests/world_service_auth.rs`, `tenor/tests/admission_service.rs`; malformed claims fail before DID resolution: `xrpc/tests/service_auth.rs`                                                              |
| Generic writes cannot forge World records or make the roster and GM audit Spaces public                                                                            | `tenor/tests/world_service_auth.rs`, `tenor/tests/world_spaces.rs`: rules-backed records refused, reserved Spaces stay private without restricting custom Spaces.                                               |
| A member service token cannot authorize a second World mutation, and a forged token cannot consume its identifier                                                  | `tenor/tests/world_service_auth.rs`, `tenor/tests/scenes.rs`, `tenor/tests/admission_service.rs`, `tenor/tests/identity.rs`: replay, forgery, rollback and fresh-token retries                                  |
| Private Space listings and rosters remain concealed from members without read or manage access                                                                     | `tenor/tests/space_http.rs`: filtered pagination, public reads and hidden rosters                                                                                                                               |
| DID document caching bounds stale signing keys, memory and failure retention without crossing network policies                                                     | `net::identity::tests`: key rotation, bounded entries and bytes, uncached failures, concurrent fetch ordering and policy isolation                                                                              |
| Only a permitted member opens a scene; the opener stays in its published cast                                                                                      | `tenor/tests/scenes.rs`; `apps/web/e2e/journey.e2e.ts` checks the browser and projected cast                                                                                                                    |
| Published cast and closure govern admission before and after shard replay                                                                                          | `tenor/tests/scenes.rs`, `tenor/tests/admission_service.rs`, `rules/tests/world_properties.rs`                                                                                                                  |
| An admitted post's identical retry returns its receipt after membership or cast removal; changing the request is refused                                           | `tenor/tests/admission_service.rs`: removed membership and cast, changed post and World                                                                                                                         |
| Fetcher GETs and SDK destination checks refuse non-public IP literals before connecting, while allowing public literals and explicit local access                  | `net::tests`: IPv4/IPv6 special-use classes, mapped IPv6 and alternate IPv4 encodings; raw SDK clients must call `check_destination` on untrusted URLs                                                          |
| Cross-origin login starts, unbound callbacks and unsafe cookie-authenticated requests are refused                                                                  | `appview/tests/auth_http.rs` (PostgreSQL and the real XRPC router)                                                                                                                                              |
| An AppView callback rejects a different state or issuer, and login refuses external or ambiguous return paths                                                      | `appview/tests/auth_http.rs`, `appview::auth::login::tests`                                                                                                                                                     |
| AppView OAuth session grants and pending state require the correct sealing key, row and purpose; opaque cookies cannot be recovered from the database              | `appview/tests/auth_store.rs`                                                                                                                                                                                   |
| Concurrent refreshes use a rotating token only once; cancellation or uncertain refresh cannot resurrect it                                                         | `appview/tests/auth_store.rs`: concurrent, cancelled, remote-failure and replacement-write-failure cases                                                                                                        |
| A stalled session's refresh waiters are bounded and cancellation-safe and do not block another session                                                             | `appview/tests/auth_store.rs`: per-session fairness, saturation and cancellation                                                                                                                                |
| Pending logins bind to one browser and are consumed once; expiry and logout prevent further session access, including a logout racing refresh                      | `appview/tests/auth_store.rs`                                                                                                                                                                                   |
| DPoP PDS calls handle nonce challenges, bounded responses and confidential assertions; service tokens remain bound to the member, audience and method              | `appview::auth::pds::tests`                                                                                                                                                                                     |
| Signup persists the new identity. Replacing an account invalidates its old cookie.                                                                                 | `appview/tests/oauth_e2e.rs`, `journey.e2e.ts`: provider selection, signup, sign-out and sign-in.                                                                                                               |
| Signup announces the hosted suffix on a narrow screen. Sign-in expands only short names and requires confirmation to replace expired sessions.                     | `home.svelte.test.ts`, `player-portal.e2e.ts`, `SignIn.svelte.test.ts`: guest signup link, advertised domain, independent handles, displayed account and both OAuth starts.                                     |
| Switching accounts blocks stale writes and late consent without discarding the original editor. Signing out all accounts affects only this browser.                | `appview/src/auth/accounts/tests.rs`, `AccountBar.svelte.test.ts`, `accounts.e2e.ts`: concurrent switches, pending login, delayed close, another tab or browser and failed account listing.                     |
| An ordinary login cannot complete after another login superseded it or after logout cancelled it.                                                                  | `appview/src/auth/accounts/tests.rs`, `appview/tests/auth_http.rs`: stale starts, racing callback exchanges and replacement after expiry.                                                                       |
| Only an operator can issue, list and revoke hosted signup codes. The PDS rejects spent and revoked codes.                                                          | `appview/src/admin/tests.rs`: browser authorization, redacted errors and restricted proxy. `admin.e2e.ts` (opt-in): local invite-only PDS and direct non-operator requests.                                     |
| Local sign-in checks reject the wrong upstream without printing private URLs or response text                                                                      | `browser-readiness.test.ts`: wrong status, missing signup form and allowlisted failure categories.                                                                                                              |
| Signup can start at a configured OAuth entryway when its PDS metadata endpoint is absent, but not when discovery is invalid or unavailable                         | `appview::auth::login::tests`                                                                                                                                                                                   |
| AppView OAuth metadata publishes a public key matching its confidential signer without revealing the private scalar                                                | `appview/tests/auth_http.rs`: client metadata and JWKS checked through the router                                                                                                                               |
| Private OAuth consent must keep the same owner session and cannot install extra scopes or overwrite a newer grant                                                  | `appview::auth::private_consent::tests`, `appview/src/auth/accounts/tests.rs`: scope checks, competing installs and account switches. `members-world.e2e.ts` and `member-play.e2e.ts`: PDS denial and approval. |
| Owner consent returns to setup or play without putting a creation attempt in the play URL. A different owner cannot resume the draft.                              | `appview/src/auth/private_consent/reentry_tests.rs`, `creation.svelte.test.ts`: approved, denied and retry callbacks, account switches and older drafts.                                                        |
| Private World creation consent accepts the configured bare tenor host DID, not a World service fragment                                                            | `appview::auth::private_consent::tests::creation_consent_uses_the_configured_bare_tenor_target`; joined pinned-PDS check verifies the granted scope and JWT audience.                                           |
| A private scene reader verdict requires a current, directly delegated, app-attested credential for the exact reader and scene                                      | `tenor/tests/reader_access.rs` checks the controlled router, holder and member binding, generation, app policy, revocation and no writes.                                                                       |
| Private scene consent grants only the selected scene, and a replaced or removed reader cannot release staged material                                              | `appview::auth::private_consent::tests` checks exact read and post scopes; the joined pinned-PDS check uses freshly consented readers, a separate sponsor and one already admitted post.                        |
| A private scene selection keeps the original opener session and generation without extending the wire receipt; an incomplete roster is not an authoritative miss   | `appview::writes::world::members_scene::tests` and `appview::private_spaces::credential::scene::tests` exercise the two selection sources.                                                                      |
| One browser choice survives replica change without extending its deadline; cancellation, expiry and logout fence callbacks                                         | `appview::auth::scene_continuation::tests` runs separate session stores against PostgreSQL and checks the sealed callback purpose and atomic grant/choice update.                                               |
| A read-only AppView cannot start Post consent or install a late Post callback, and neutral status never invalidates an interrupted refresh                         | `appview::auth::scene_continuation::{tests,posting_tests}`: two AppViews share PostgreSQL, exact choice and pending-cookie binding; wrong session preserves original pending and grant.                         |
| World creation capability is read-only and distinguishes unavailable service from a disabled flow                                                                  | `appview::auth::private_consent::tests::creation_capability_reads_only_the_current_browser_grant` (PostgreSQL and real AppView routes): exact provider, outage, interrupted refresh and no redirect wire.       |
| A private World receipt lookup needs fresh same-owner approval and spends it at most once                                                                          | `appview::auth::private_consent::tests` checks exact binding and cross-replica use; `appview::auth::store::tests` checks atomic failure.                                                                        |
| Current members discover scene links from a known World; outsiders and removed members see no directory                                                            | `appview::private_spaces::credential::reader_tests`, `appview::auth::private_consent::tests`: live membership, consent loss, private failures, database outage.                                                 |
| Only an explicit scene label is shared with World members. Neither the title nor read permission comes with the choice.                                            | `tenor/tests/fixtures/members_identity.rs`, `appview::private_spaces::credential::reader_tests`, `directory.svelte.test.ts`, `member-play.e2e.ts`: stale choices, multiple scenes and separate read approval.   |
| One player cannot accept another’s invite, replay an old membership change or keep writing after removal                                                           | `tenor/tests/fixtures/membership.rs`, `appview::writes::world::membership`, `Membership.svelte.test.ts`, `campaign.e2e.ts`. Guarded browser cases use explicit invitations.                                     |
| Player suggestions require public evidence. Hosted hints need a matching active repo; concurrent bylines share a cache refresh after an outage.                    | `appview/src/auth/players/tests.rs`, `appview/src/auth/players/hosted_tests.rs`: deleted cards, inactive and mismatched accounts, retained hints and new signups.                                               |
| An invitation uses the verified DID, not a stale handle. Searching Bluesky needs a separate request and sends no World details.                                    | `Membership.svelte.test.ts`, `campaign.e2e.ts`, `member-play.e2e.ts`: changed handles, verified invitation and acceptance by the intended player.                                                               |
| The hosted World list shows only the caller’s current memberships and invitations. Even an empty page can have a continuation bound to that player.                | `tenor/tests/fixtures/member_worlds.rs`, `appview/src/writes/world/member_worlds.rs`, `member-play.e2e.ts`: authenticated POST, no-store, cursor isolation, removal, replay and unexpected fields.              |
| On an invite-only tenor, foreign accounts can list their public Worlds and invitations only. A host status outage returns 503 without spending the token.          | `tenor/tests/fixtures/member_worlds.rs`, `xrpc/tests/server.rs`: moved owner on the same router, inactive player, rate limit, same-token retry and forged grants.                                               |
| Membership POST reports current scene policy. Public Worlds open without private consent; stale status cannot enable private access.                               | `tenor/tests/fixtures/membership.rs`, `directory.svelte.test.ts`: owner and member checks, private play off, failed refresh, direct and listed invitations and explicit scene lookup.                           |
| Leaving revokes private access. A retry cannot remove a newer membership, and privileged members cannot leave this way.                                            | `tenor/tests/fixtures/membership.rs`, `appview/src/writes/world/membership.rs`, `Membership.svelte.test.ts`: role changes, actor, revision and lost reply.                                                      |
| A shared public character link follows edits and stops working after deletion. A stale editor cannot remove a newer card.                                          | `appview/src/writes/characters/changes.rs`, `CardActions.svelte.test.ts`, `characters.e2e.ts`: owner and version checks, cancelled changes, conflicting edits and signed-out readers.                           |
| Bylines retain the admitted author DID. Private readers request labels only for visible places, without sending scene details.                                     | `appview/tests/public_reads/directory.rs`, `appview/src/private_spaces/scene.rs`, `MemberSceneThread.svelte.test.ts`, `member-post.e2e.ts`: handle changes, pinned identity, timestamps and withheld places.    |
| A resumed public post uses the chosen author and character once, even across a reload                                                                              | `campaign.e2e.ts`, `scene-controls.svelte.test.ts`, `CharacterForm.svelte.test.ts`, `appview/tests/post_writes.rs`: stale tabs, account binding, retry and admission.                                           |
| Posting cannot silently reapply a stale cast over a newer removal. A switch cannot discard an unconfirmed character edit.                                          | `scene-controls.svelte.test.ts`, `CharacterForm.svelte.test.ts`, `CardActions.svelte.test.ts`: cast revision before posting and cancelled navigation.                                                           |
| A public bookmark resumes at the saved place without giving the next account its history                                                                           | `reading.test.ts`, `reading.svelte.test.ts` and `campaign.e2e.ts`: inclusive resume, account-local places, unavailable and later posts.                                                                         |
| Internal free-form rolls retain one outcome across restart without letting a changed input reuse a reservation                                                     | `tenor::dice::issuance::tests`: changed pins, replay, restart, cast, sanctions and cutoff. Separate from scene admissions; standalone issuance and signed results remain untested.                              |
| The member entry page can observe pending status after OAuth without granting access to a cross-origin document or fetch.                                          | `apps/web/src/lib/server/member-play.test.ts` checks the fixed AppView GET and off/unavailable handling; `apps/web/e2e/member-play.e2e.ts` exercises real owner and reader accounts.                            |
| Reload never sends private prose. Another authorized member reads only the admitted version at its exact place.                                                    | `member-post.e2e.ts` (opt-in): separate read and post approvals, publication before an independent read, and explicit status check after reload.                                                                |
| Only the original player can retry a pending scene opening or post in that tab. Switching accounts cannot discard another player’s attempt.                        | `directory.svelte.test.ts`, `MemberPostControls.svelte.test.ts`: explicit retry by attempt ID, no stored draft, cancelled account switch and unconfirmed publication.                                           |
| A failed page request hides the scene but retains unsent text or an uncertain send for the same selection in memory.                                               | `directory.svelte.test.ts`, `MemberPostControls.svelte.test.ts`: network failure, recovery and cancellation without storing prose.                                                                              |
| A did:web resolves only on the domain host it names, refusing URL syntax or a non-domain host in the authority                                                     | `net::identity::tests`: encoded ports, malformed authority and numeric-host refusals                                                                                                                            |
| A World mutation whose HTTP response times out still commits, and a fresh-token retry with the same operation returns its original outcome                         | `tenor/tests/limits.rs`                                                                                                                                                                                         |
| Ordinary requests beyond the in-flight limit are shed with 503 and over-deadline requests get 504; the firehose outlives the deadline under its own connection cap | `xrpc/tests/limits.rs`, `tenor/tests/limits.rs`, `appview/tests/limits.rs`                                                                                                                                      |
| Scene-control discovery agrees with cast and close authorization for generated roles and grants, and loses a removed role                                          | `tenor/tests/scenes.rs`                                                                                                                                                                                         |
| GM scene controls appear only with current permission, and a closed scene hides the composer                                                                       | `apps/web/src/routes/w/[world]/play/[scene]/scene-controls.svelte.test.ts`                                                                                                                                      |
| Pages render signed out with a notice when the AppView fails; a 401 is signed out and a misconfigured origin still fails                                           | `apps/web/src/routes/layout-session.test.ts`, `SessionUnavailableNotice.svelte.test.ts`                                                                                                                         |
| Durable outbox session references never reveal or replace browser cookies and stop working after expiry or revocation                                              | `appview/tests/auth_store.rs`: reference restoration, mixed refresh and logout race                                                                                                                             |
| Public World names and scene casts survive redelivery and legacy URI replay; unchanged polls reuse credentials without rewrites; private profiles stay private     | `appview/tests/public_reads.rs`, `appview/tests/public_space.rs`                                                                                                                                                |
| Outbound World service and public-Space credential requests cannot be redirected to untrusted destinations or unbounded responses                                  | `appview/tests/write_client.rs`, `appview::public_space::tests`                                                                                                                                                 |
| Public posting checks the exact public World scene before storing a new request and again before sending its body to the author’s public repository                | `appview/tests/post_writes.rs`: Space-only scene, mismatched public record, proof loss and expired lease                                                                                                        |
| A local World cutoff stops new public post sends; uncertain prior attempts may only be read back                                                                   | `appview/tests/post_writes.rs`: delayed scene proof, grant refresh, nonce retry, rebuild and same-author queue progress across Worlds                                                                           |
| A busy session retries an unsubmitted PDS write; revocation pauses it; an expired lease cannot finish another worker's generation                                  | `appview/tests/post_writes.rs`: `fault_busy_session_retries_the_unsubmitted_pds_write` and lease/revocation cases                                                                                               |
| Retrying a post after a lost response keeps one author-scoped TID, record, admission and original URI/CID; changed reuse is rejected                               | `appview/tests/post_writes.rs`, `apps/web/e2e/journey.e2e.ts`                                                                                                                                                   |
| A PDS write committed before its response is lost is read back, compared and admitted once; a conflicting existing record is never admitted                        | Public admission: `appview/tests/post_writes.rs`. Personal PDS private transport only (no private admission): `appview/tests/private_post_pds.rs` checks exact Space read-back and create-only conflicts.       |
| A private post attempt keeps its exact author version and recovery state across AppViews without keeping the draft                                                 | `appview/src/writes/members_post/tests.rs`: PostgreSQL allocation race with different drafts, no prose in the opened journal, and a stale claim cannot replace a later receipt.                                 |
| An old admission keeps its exact place and may gain publication evidence only on explicit body-free retry                                                          | `appview/src/writes/members_post`: PostgreSQL old JSON row, exact owned-claim progression, and malformed markers. The joined fixture counts real author record requests separately from authentication.         |
| A private post retry/status cannot carry prose or a replacement target; admitted places must be exact browser numbers                                              | `appview/src/writes/members_post/wire.rs`: strict action decoding, multibyte body limit, canonical selection, and place bounds.                                                                                 |
| Transient tenor 401/503 retries use fresh tokens without pausing; an exhausted admission reports failure and releases later posts                                  | `appview/tests/post_writes.rs`: transient authentication/unavailability and bounded queue-head failure                                                                                                          |
| A non-cast or nonmember post is refused and never appears in the public scene; only its author can read a delayed refusal reason                                   | `appview/tests/refused_post.rs`, `apps/web/e2e/journey.e2e.ts`                                                                                                                                                  |
| Invalid public scene records and non-string post bodies do not become rendered content                                                                             | `apps/web/src/routes/w/[world]/play/records.test.ts`                                                                                                                                                            |
| A member signs up, creates and backs up a World, opens a scene and sees the exact admitted post at its first place                                                 | `appview/tests/live_journey.rs`, `apps/web/e2e/journey.e2e.ts`                                                                                                                                                  |
| Retrying a scene-opening operation after a lost response returns the same scene and creates no second scene                                                        | `appview/tests/live_journey.rs`, `apps/web/e2e/journey.e2e.ts`                                                                                                                                                  |
