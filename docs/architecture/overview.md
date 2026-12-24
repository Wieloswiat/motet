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
  drives public post creation and `play.submitAdmission` calls to tenors.
  Members-only play uses a separate, request-driven path through private
  Spaces, not Tap or the public outbox.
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
- **HTTP bounds**: by default the AppView and the tenor admit 128 ordinary
  requests at once (503 when saturated) with a 30-second deadline (504).
  Members-only play requires an AppView deadline of at least 45 seconds.
  Tenor firehose subscriptions have no request deadline and a separate cap of
  64 connections. A timed-out shard call may already be queued: the shard writer
  still finishes it and records its receipt, so a retry with the same operation
  ID and a fresh service token returns that original outcome.
- **Workers**: `motet-render-worker` (`crates/render`) compiles untrusted Typst
  in a separate, restricted process, applying hard-ceiling OS `rlimit`s and a
  bounded `stdin` cap before reading or parsing the job
  ([ADR 0008](../adr/0008-rendering.md),
  [ADR 0027](../adr/0027-typst-rendering.md)). Image proxying and World exports
  come later. Signed-in players can request a prose preview of a public
  post or draft. The worker and browser accept only text and a short list of
  semantic elements, without attributes. An unsupported post stays readable as
  source. The AppView runs one preview at a time; it does not cache drafts.
- **The web app** (`apps/web`) gets play data from the AppView. Home and
  `/search` use `appview::directory` to find public Worlds by name, handle or
  DID. Signed-in players can also find Worlds with their own visible, admitted
  public posts. Neither that history nor this browser's recent visits show
  membership. `/settings` manages accounts and reading preferences. `/design`
  uses sample data for studies including the inbox, profiles, applications,
  lore and GM dashboard. Real screens use Motet's default appearance until
  World themes are projected ([ADR 0020](../adr/0020-appview-backed-web-screens.md)).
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
  same-origin form POST returning `authorizeUrl` JSON. The PDS handles
  passwords, mail and OAuth approval ([ADR 0029](../adr/0029-player-portal.md)).
  The `Access::AppviewSession` rule permits **either**:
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
- **Browser accounts**: `appview::auth::accounts` keeps up to five sessions in
  one browser. Switching selects one account across tabs. Signing out of one
  leaves the others signed in. For multi-account writes, `X-Motet-Account`
  must match the active DID; a stale tab cannot select the writer by header.
  The hosted World directory, private scene reader and composer, and signup
  invitation controls require a browser session, not a service token.
- **AppView write grants and delegation**: ordinary OAuth sign-in requests
  `atproto`, repo access for Motet posts, profiles and characters, and `rpc:`
  permissions with `aud=*` for specific tenor methods. It does not grant
  access to private scene content. AppView methods that delegate to a member's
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
  Public posting allocates an author-scoped TID in `service.outbox`, persists the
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
  batches. `rules::world::World::apply` deduplicates retries by `OperationId`
  and rejects reuse for a different command.
- **Post rolls**: a public or members-only post can request one simple roll
  such as `2d6+3`. The tenor reads the request from the exact author record.
  `tenor::dice::roll_post` draws the faces only on the first admission of a
  post URI. `tenor::publication` saves the result, not the seed, in that
  transaction and publishes it with the admission to the same audience.
  Retries cannot reroll. This is not a separately signed dice result.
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
- **Private snapshots** ([private Spaces plan](private-spaces-plan.md)):
  on a private read, the AppView verifies snapshots and uses the public
  indexer's archive order. Public segments stay V1. Private segments point
  to encrypted evidence in a separate bucket. World snapshots use V2. V3
  tracks author versions and removals without storing pending prose. Keeping
  a body requires an exact, current admission in the same scene generation.
  A snapshot contains at most 4,096 records, and a private evidence object
  is capped at 8 MiB before encryption. Replay does not read bodies or body
  keys. It stops if the evidence store, its master
  key, or a required evidence object is missing. Run rebuilds with ingestion
  stopped. The projection retains each author's last observed removal even if
  that address returns with the same CID. This is not a timeline across author
  and World repositories, or proof of erasure.

## Joining a World and playing

**Signup and World invitations are separate.** At `/admin`, only configured
operator DIDs can list, issue or revoke player signup codes. The AppView
checks the active browser account on every request. A proxy beside the PDS
exposes just those operations, not general PDS administration.

**Starting a World.** The browser generates the owner's PLC rotation key.
For public Worlds, the owner downloads the encrypted file and confirms saving
it before publication. The World can be visible while setup is incomplete:
the owner must re-import the file and verify the passphrase locally to finish
setup. For members-only Worlds, verification precedes World-specific approval
and creation. The private key and passphrase stay in the browser. The backup
protects the World's identity, not its data.

**Joining.** The owner can check a handle or enter a DID. Invitations target
the DID. The invitee accepts or declines from that account. The tenor checks
the invitation revision, signed permissions and caller before changing
membership. Ordinary members can leave; the owner can remove them. There is
no public roster or role editor.

**Posting.** In both kinds of World, posting requires membership, a place in
the cast and an open scene. Publishing to the author's PDS does not guarantee
admission. Both scene readers let players filter in-character and
out-of-character posts. Bylines show the author's handle when available and
let readers inspect the DID.

**Public play.** Anyone can read public scenes. Players with permission can
open scenes, change casts and close scenes. Authors can publish, edit and
delete public character cards. A public in-character post can name one of the
author's cards by URI. The byline links to the current card when available;
changing it doesn't rewrite old posts. Players can save public drafts and
reading places per account in this browser. These unencrypted copies survive
sign-out. Neither feature stores private scenes.

Authors can delete their own admitted public post at its exact version. Once
Tap delivers the deletion, Motet hides earlier versions without waiting for a
World closing. Recreating identical bytes at the same URI has the same CID;
without a closing the old admission cannot be distinguished by CID alone.
Neither deletion nor a World visibility change recalls public copies.

**Members-only play** is off by default. In [invited mode](private-spaces-plan.md#private-play-for-invited-players),
private actions require active accounts on the configured invite-only PDS.
Players on other providers can still join public Worlds. At `/play/continue`,
players can enter a World DID or ask the configured tenor for Worlds they own,
have joined or are invited to. This list includes public and eligible private
Worlds, not rosters or scenes. It grants no access.

Owners can open members-only scenes and choose the cast. All current World
members can read, not just the cast. An optional directory label is visible to
all members and never inferred from the title. Motet requests separate consent
for the roster, the selected scene and posting. The AppView rechecks the
reader's access before releasing prose. Private bylines identify the player,
not a character. Posts and their admissions go to Space repos, not the
public firehose.

## Still to come

- **Private Spaces in the AppView** (proposed [ADR 0022](../adr/0022-private-space-ingestion.md)):
  general ingestion, missed notification recovery and payload-key erasure
  are not complete. A read cutoff can hide public scenes and exact versions
  after a rebuild. No live switch sets it. Conversion still needs to drain
  pending writes, preserve members' access to history and warn owners that
  public records may remain downloadable outside the AppView.
- **Typst output formats** ([ADR 0027](../adr/0027-typst-rendering.md)):
  adding allowlist-filtered semantic HTML + inline SVG (`shiroa` / Typst 0.15
  `typst-html`) for immediate SSR prose and universal fallback alongside
  `typst.ts` (`reflexo-typst`) preprocessed vector artifacts. Explicit prose
  preview and static SVG output do not implement those automatic layouts.
- **Signed dice** (proposed [ADR 0024](../adr/0024-durable-dice.md)):
  `rules::dice` and `tenor::dice` support sealed seeds and restricted roll
  slots internally. Separate XRPC issuance, inline attestations and recovery
  across World migrations remain future work.
- **Recovery**: a projection rebuild needs the original archives and keys.
  It is not a backup or a portable World export. The [OVH configuration](../../deploy/k8s/README.md#player-accounts)
  puts player accounts, World state and protected storage on one node.
  Invited mode alone does not establish mail delivery, off-node recovery or
  the other [release gates](private-spaces-plan.md#release-gates).
- **Reference TypeScript Spaces PDS** ([ADR 0017](../adr/0017-rust-pds-local-network.md)):
  the [local network](../local-network.md) currently runs PLC, relay, Tap, the
  atproto-crates Rust PDS, the tenor and the AppView under `devenv up`;
  cross-implementation coverage with the reference PDS remains deferred.
