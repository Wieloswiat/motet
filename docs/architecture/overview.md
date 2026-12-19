# Architecture overview

This is the map from Motet's design to its code. The background research and
motivation live in [the backend plan](../plan.md); the active architectural
decisions live in [the ADRs](../adr/README.md).

## The parts

```text
 people's PDSes and World's public repo ──► relay ──► Tap ──► AppView indexer
                                                                   │
                                                    projections ◄── archive
 web app / atproto-proxy clients ◄── HTTPS ──► AppView API ──► outbox worker ──► PDSes / tenor
                                                    └── member service auth ──► tenor ──► World's repo and Spaces
```

- **The AppView** (`crates/appview`), which Motet runs. Its indexer consumes
  public events from Tap, appends verified batches to the **archive** in object
  storage, and applies them to the PostgreSQL **projections** pages read from.
  Its API serves Motet's XRPC methods to the SvelteKit web app and to
  independent `atproto-proxy` service-auth clients alike. Its outbox worker
  drives create-only writes to authors' PDSes and `play.submitAdmission` calls
  to tenors until each reaches a terminal outcome.
- **The tenor** (`crates/tenor`), which anyone can run. It hosts each World as
  a group account ([ADR 0013](../adr/0013-tenor-hosts-worlds.md)): the World's
  `did:plc` (with the owner's rotation key first), its signed public repo and
  firehose, and its Spaces as authority and host. Members act as the World with
  single-use service tokens minted by their own PDS
  ([ADR 0018](../adr/0018-world-service-auth.md),
  [ADR 0021](../adr/0021-single-use-member-tokens.md)). The tenor is purely
  request- and Space-notification-driven — it runs no Tap consumer or SQL
  database, so self-hosting needs only the `motet-tenor` binary, its master key
  and one S3-compatible bucket
  ([ADR 0014](../adr/0014-tenor-state-in-slatedb.md),
  [ADR 0026](../adr/0026-request-driven-tenor.md)). Every World mutation runs
  on its shard's single writer, commits to a fenced log in the bucket, and
  lands in SlateDB.
- **HTTP bounds**: the AppView and the tenor admit at most 128 ordinary
  requests at once (503 when saturated) with a 30-second deadline (504). Tenor
  firehose subscriptions bypass that deadline under a separate cap of 64
  connections. A timed-out shard call may already be queued: the shard writer
  still finishes it and records its receipt, so a retry with the same operation
  ID and a fresh service token returns that original outcome.
- **Workers**: `motet-render-worker` (`crates/render`) compiles untrusted Typst
  in a separate, restricted process, applying hard-ceiling OS `rlimit`s and a
  bounded `stdin` cap before reading or parsing the job
  ([ADR 0008](../adr/0008-rendering.md),
  [ADR 0027](../adr/0027-typst-rendering.md)). Image proxying, email and World
  exports come later. Signed-in players can request a prose preview of a public
  post or draft. The worker and browser accept only text and a short list of
  semantic elements, without attributes. An unsupported post stays readable as
  source. The AppView runs one preview at a time; it does not cache drafts.
- **The web app** (`apps/web`) talks only to the AppView. Home uses the shelves
  design: recent Worlds visited in this browser, a link to create a World,
  and a lookup by handle or DID. Recents are not a list of memberships. The
  Continue shelf rechecks up to six public scenes saved by this account on this
  browser. It stores places, not titles or posts. Players can explicitly save
  public drafts on the same device. These copies are not encrypted and survive
  sign-out. Neither feature stores private scenes. Your Worlds and Discover
  still need account and discovery data. `/design` lists the sample-data screens;
  it is not a player directory. Real screens use Motet's default appearance
  until World theme records are projected ([ADR 0020](../adr/0020-appview-backed-web-screens.md)).
- **The Theme Creator** (`apps/theme-creator`) edits a theme record. It remains
  the standalone exported tool, not yet wired to World storage.

## Five ideas, and where each lives

| Idea                                                              | Where it is enforced                                                                                                                      |
| ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Repositories hold the truth; projections rebuild from the archive | `appview::projection::apply` is the sole writer of projections for live ingestion and offline `rebuild`; `appview/tests/rebuild.rs`       |
| A post counts once the World admits it                            | `rules::world` decides; `tenor::admission` reads the pinned `(uri, cid)` back from its author's repo first; `rules::view` derives scenes  |
| A World is a group account on its tenor                           | `tenor::{identity,keys,repo,sync,spaces,authorization}`: hosted repos, role-backed Spaces and member-attributed service writes            |
| Spaces are part of the design                                     | `spaces` defines audiences and per-reader freshness (`decide`); `appview::private_spaces::access` binds reader leases (`PrivateResponse`) |
| Buckets for what must last, PostgreSQL for what must be queried   | `log`: bounded offset listing, group commit, fencing and read-back reconciliation, shared by the tenor's shard and the AppView's archive  |

## Contracts and their code

Each implementation contract has one home in the workspace:

- **Endpoint authorization**: `xrpc::Registry` declares every method with its
  `Access` rule. `xrpc::server` verifies the route and HTTP verb first, rejects
  requests carrying both `Cookie` and `Authorization` headers (`400 InvalidRequest`)
  so credentials cannot be confused, authenticates and authorizes the caller,
  and only then extracts a WebSocket upgrade or reads the bounded body.
- **Service auth**: `xrpc::service_auth` checks audience, exact method (`lxm`)
  and lifetime before resolving the issuer's `#atproto` key. DID documents are
  cached for at most five seconds; a DID inside a request body is never the
  caller. Resolver outages return 503 `UpstreamFailure` without consuming the
  token; invalid credentials return 401.
- **Unified AppView XRPC auth and sessions**: `appview::auth` runs the
  confidential OAuth client on the shared HTTPS origin (`MOTET_APPVIEW_PUBLIC_ORIGIN`),
  setting an opaque `__Host-motet_session` (`HttpOnly`, `Secure`, `SameSite=Lax`)
  cookie and sealing grants, DPoP keys and PKCE state in PostgreSQL with
  serialized cross-instance refresh. Sign-in and signup start with a
  same-origin form POST returning `authorizeUrl` JSON. Methods declared with
  `Access::AppviewSession` accept **either**:
  1. a browser `Caller::AppviewSession` cookie — requiring `Origin == MOTET_APPVIEW_PUBLIC_ORIGIN`
     on unsafe HTTP methods, emitting `Cache-Control: private, no-store` and
     `Vary: Cookie, Authorization`, and suppressing CORS headers so wildcard
     CORS never touches cookie responses; **or**
  2. a verified `Caller::Service` bearer token addressed to
     `MOTET_APPVIEW_SERVICE_DID` with a bare account `iss` (no service fragment)
     and `lxm` matching the exact NSID.
     `at.motet.pilot.auth.getSession` and `at.motet.pilot.getPostStatus` serve
     both caller kinds directly (`getSession` resolves a verified handle or
     returns `handle.invalid`).
- **AppView write grants and delegation**: OAuth requests `atproto`, repo
  access for Motet posts, profiles and characters, and `rpc:` permissions with
  `aud=*` for each tenor method. AppView methods that delegate to a member's
  PDS or a World's tenor (`beginWorld`, `finishWorld`, `openScene`,
  `setSceneCast`, `closeScene`, `getSceneControls`, `createPost`) call
  `auth::Server::delegated_session`: when invoked with `Caller::Service`, the
  AppView consumes the token's nonempty `jti` once in PostgreSQL and looks up
  an active unrevoked AppView OAuth `SessionRef` for that account. If the
  caller has no active AppView OAuth grant, it returns `403 Forbidden` with
  error `OAuthSessionRequired` (independent clients without an AppView OAuth
  grant can sign in to the AppView or call the tenor directly).
- **AppView write routing**: `MOTET_APPVIEW_TENOR_URL` and
  `MOTET_APPVIEW_TENOR_DID` select the default tenor for World creation, with
  the owner's sole PLC rotation key kept in the browser. Later World-scoped
  calls resolve the World's `#motet_tenor` endpoint through `motet-net`.
  Posting allocates an author-scoped TID in `service.outbox`, persists the
  `publishing` stage before calling `createRecord`, reconciles lost PDS
  responses by read-back, and retries `at.motet.pilot.play.submitAdmission`
  with fresh service tokens up to six attempts before failing that head item so
  later posts proceed.
- **OAuth key custody**: `MOTET_APPVIEW_SERVICE_DID` names the AppView's
  service-auth audience, `MOTET_APPVIEW_PUBLIC_ORIGIN` sets the canonical HTTPS
  origin, and `MOTET_APPVIEW_DEFAULT_PDS` selects the signup PDS or OAuth
  entryway. After signup through an entryway, the new account's PDS must
  confirm that the entryway is its authorization server.
  `MOTET_APPVIEW_OAUTH_SIGNING_KEY_FILE` (P-256 scalar) and
  `MOTET_APPVIEW_SESSION_KEY_FILE` (32-byte sealing key) must persist outside
  PostgreSQL across restarts.
- **World authorization and maintenance**: `tenor::authorization` checks the
  verified member's current World roles and opensocial grants inside the shard
  transaction, consumes each mutation token's `jti` once, and appends the
  member-attributed audit record in the GM Space atomically. Background
  maintenance sweeps expired World reservations, service-token `jti`s, issued
  Space credentials and delegation/attestation replay entries in bounded
  batches.
- **Serialized World commands and seeded dice**: `rules::world::World::apply`
  deduplicates retries by `OperationId` and refuses payload reuse.
  `crates/dice` (`SeededSource`, `SEED_ALGORITHM_VERSION = "motet-dice-chacha20/1"`)
  and `rules::dice::Dice` implement deterministic sealed-seed roll reservations
  (`Phase::{Accepted, Recorded, Published}`) and older-export slot freezing
  ([ADR 0024](../adr/0024-durable-dice.md)).
- **Outbound HTTP**: `net::Fetcher` enforces HTTPS, refuses redirects and
  non-public addresses after DNS resolution, and bounds time and response size
  (opting into private addresses only in local development). To use HTTP for
  the configured S3 endpoint without relaxing federation checks, set
  `MOTET_S3_ALLOW_HTTP=true` and leave `MOTET_ALLOW_PRIVATE_NETWORK` unset.
- **Rendering**: `render::worker::run` lowers OS `rlimit`s (`AS`, `CPU`,
  `NOFILE`, `CORE = 0`) to `Limits::CEILING` and bounds `stdin` to
  `Limits::MAX_INPUT_BYTES` before parsing JSON, then tightens `rlimit`s to the
  clamped job limits and compiles inside `render::world::Sandbox` (only the
  post source, bundled fonts, package mirror and fixed post date).
- **Tap ingestion and public Space metadata**: `appview::tap` batches verified
  public repo records and identity updates from `MOTET_APPVIEW_TAP_URL`,
  acknowledging them only after archive and projection commits.
  `appview::public_space::Client` reads declared public Worlds' `meta` Space
  profiles, caching verified anonymous Space credentials until near expiry and
  skipping `getRecord` whenever the Space commit `rev` has not advanced past
  the projected revision.

- **Private snapshot archive, internal only** ([ADR 0022](../adr/0022-private-space-ingestion.md)):
  AppView can append a verified members-scene repository snapshot using the
  public indexer's archive order. Public segments stay V1; a private V2
  segment contains only an opaque locator for separately stored, encrypted
  evidence. Each revision records changed pins and removals, not the full
  manifest. An unchanged version needs no new payload or key; the index
  checks a historical version's payload only if that version reappears. Both
  replay and planning check the scoped keys against the authenticated
  repository digest. A snapshot contains at most 4,096 records, and a
  private evidence object is capped at 8 MiB before encryption. Replay does
  not read bodies or body keys. It stops if the evidence store, its master
  key, or a required evidence object is missing. Run rebuilds with ingestion
  stopped. The projection retains each author's last observed removal even if
  that address returns with the same CID. This is not a timeline across author
  and World repositories, or proof of erasure. No production settings, job, or
  reader route uses this path.

## Joining a World and playing

The owner can invite a specific DID. The invitee accepts or declines from
that account. The tenor checks the invitation revision, the signed World
permissions and the caller again before changing membership. The owner can
remove ordinary members, not edit privileged roles through this interface.
Invitation, membership, scene cast and OAuth consent are distinct. There is
no public roster or application inbox.

Players can publish character cards and use their own characters on public
in-character posts. A post names a character URI. The scene shows its
current public name, when available, alongside the author's DID. The name
can change and is not a historical snapshot or a World endorsement.

Public post deletion hides earlier versions on Motet without waiting for a
World closing. Recreating identical bytes at the same URI has the same CID;
without a closing the old admission cannot be distinguished by CID alone.
Neither deletion nor a World visibility change recalls public copies.

## Still to come

- **Private Spaces in the AppView** ([ADR 0022](../adr/0022-private-space-ingestion.md)):
  guarded local play uses per-session consent, current membership, reader leases
  and protected storage. General ingestion, missed notification recovery,
  production restore and payload-key erasure are not complete. An independent
  read cutoff can hide public scenes and exact versions after a rebuild. No
  live switch sets it; converting an existing World still needs a drain,
  owner disclosure and authorized access to its formerly public history.
- **Typst output formats** ([ADR 0027](../adr/0027-typst-rendering.md)):
  adding allowlist-filtered semantic HTML + inline SVG (`shiroa` / Typst 0.15
  `typst-html`) for immediate SSR prose and universal fallback alongside
  `typst.ts` (`reflexo-typst`) preprocessed vector artifacts. Explicit prose
  preview and static SVG output do not implement those automatic layouts.
- **Live tenor dice and World exports** ([ADR 0024](../adr/0024-durable-dice.md)):
  wiring tenor dice XRPC procedures, `atproto-attestation` inline signatures,
  publication intents, World themes, and encrypted owner export/recovery onto a
  fresh tenor.
- **Reference TypeScript Spaces PDS** ([ADR 0017](../adr/0017-rust-pds-local-network.md)):
  the [local network](../local-network.md) currently runs PLC, relay, Tap, the
  atproto-crates Rust PDS, the tenor and the AppView under `devenv up`;
  cross-implementation coverage with the reference PDS remains deferred.
