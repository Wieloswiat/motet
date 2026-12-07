# 0022. Let the AppView read private Spaces and check each reader’s access

Status: Proposed

## Context

The AppView needs to read private posts and show them only to people who still
have access. The tenor already hosts Spaces, issues credentials, tracks writers
and publishes private admissions outside the public repo. The AppView currently
reads only public data. Its `SpaceRecordEvent` represents a public snapshot and
must not carry private records.

This proposal lets the AppView sync a Space using a cached 1-hour credential
obtained through one authorized member's session, while checking each reader's
access separately. Observed role, membership and credential revocations take
effect immediately; a lightweight stateless authority check renews each active
reader's 60-second freshness lease without churning storage writes or keys.
Alice loses access when removed, even while Bob's session keeps syncing the
Space.

Local reader-lease code exists in `appview::private_spaces::access`, but it
does not yet query the authority or coordinate invalidation across instances.
Private ingestion and serving remain disabled until the
[owner decisions](#owner-decisions-before-acceptance) are accepted.

This extends [0006](0006-storage.md) and [0007](0007-projections.md). It keeps
member attribution from [0018](0018-world-service-auth.md) and
[0021](0021-single-use-member-tokens.md), and the audience rules in
[the plan](../plan.md#audience-lifecycle).

If accepted, it supersedes ADR 0018's statement that the tenor "does not mint a
World token for downstream services". `getDelegationToken` already issues
tokens with `iss=World`. Keep those tokens restricted to the local authority,
which can enforce their link to the requesting member, and refuse issuance to a
remote authority that cannot check that link.

This does not introduce World OAuth sessions or end-to-end encryption. Space
hosts, the tenor and the AppView can read private content. Space message
authentication codes (MACs) authenticate reads while preserving deniability:
they are not publicly verifiable author signatures.

### What upstream supplies and what Motet must check

These observations use atproto-crates revision
`09a868cdde938c789326f1db16ffc30bbf38c15e`, pinned in `Cargo.lock`:

- `atproto-space-client::{credential,attestation}` supplies member-PDS
  delegation, client attestation, key-bound credentials and notification
  registration. `SpaceHosts` separates the member's PDS from the Space
  authority.
- `sync` supplies `SpaceCheckpoint`, `list_repos`, `list_repo_ops`, snapshot
  reads in Spaces' STAR format, and `OplogGap`. `listRepos` learns from
  notifications; it is not a complete member list. `catch_up` holds all pages
  in memory, so a durable worker needs bounded paging.
- Credential-based `get_repo` verifies the commit MAC and the digest of the
  complete record set. `get_repo_streaming` is complete only when its record
  stream ends, and its per-response byte cap does not bound the whole stream;
  Motet must enforce a total stream cap.
- `list_repo_ops` authenticates the supplied final commit, not individual
  operations. Motet must verify that applying the operations produces the set
  described by that commit, and must hash fetched blobs against their CIDs.
- `tenor::spaces::credentials` records which member requested a locally issued
  World delegation. A remote authority cannot read that binding, and
  `tenor::spaces::http::Delegation` currently permits remote targets.
- `appview::{archive,indexer,projection}` archives data before projecting it
  and acknowledges delivery only afterward. It does not yet validate every
  record against its lexicon, implement private retention, or authorize private
  queries.

## Proposed approach

### Cache 1-hour sync credentials obtained through a member’s PDS

The tenor decides access and admission. `motet-spaces` holds the pure audience
and freshness decisions. An `appview::private_spaces` worker renews sync
credentials, discovers repos and ingests verified data using `motet-net`. The
browser talks only to the AppView.

To obtain a sync credential for a Space, the AppView must:

1. Use a signed-in member's OAuth grant to call
   `com.atproto.space.getDelegationToken` on **that member's own PDS**.
2. Present that delegation and an AppView client attestation to the World's
   Space authority at `getSpaceCredential`.
3. Require the delegation issuer to be the member, not the World. The authority
   checks that member's current opensocial roles and Space grants. Application
   identity satisfies client policy; it never replaces membership.

Request the Space OAuth scopes explicitly and ask members to re-consent when an
older session lacks them. Never forward OAuth bearer tokens to the tenor. World
mutations keep their exact-method, single-use service tokens. Reuse the
AppView's serialized session refresh and DPoP nonce handling rather than a
second refresh loop.

Verify the returned credential's authority signature, Space URI, expiry and
binding key. Generate a fresh P-256 binding key only when minting a credential,
not on every sync tick or reader check. Seal credentials and binding keys in
service storage outside the archive, bound to their identity and purpose.
Persist the delegating member (**sponsor**), session reference, credential JTI,
expiry (`SPACE_CREDENTIAL_TTL_SECS`, 1 hour) and notification-registration
expiry. Never log tokens, keys or private record bodies.

Cache the valid sync credential for each Space and re-mint near its 1-hour
expiry, or immediately on `401` or `CredentialRevoked`, using fresh single-use
delegation and attestation tokens. On renewal, the worker may switch to another
authorized member with a live, consented session. Sponsor renewal never renews
any reader's access lease. Losing the last usable member session stops both
syncing and serving that Space, even if a cached sync credential has not yet
expired.

### Find repos without reusing deleted Spaces

A World DID or invite tells the AppView where to look, not who may read. A
private World must work without a public declaration. Use a member credential
to read the `members` Space, then its verified Space index, memberships, roles
and permissions. Read a scene's access facts only with a credential for that
scene's Space. Resolve each author's current PDS from its DID with
`public_space`'s destination checks.

Maintain a durable private inventory of candidate repos from current and
historical memberships, access grants, observed writers, World admissions and
prior syncs, including never-writers and former writers. `listRepos` adds
candidates and revisions but never removes inventory entries. The tenor keeps
its own durable inventory for admission and owner recovery without depending on
the AppView, and keeps privileged inventory out of the members-visible index.

Identify a record by `(Space URI, generation, repo DID, collection, rkey)` and
a version by that identity plus its CID. Keep operations separate from content:
identical CIDs in two Spaces never share access, deletion or cache state. Bind
every job, subscription and verification to its Space generation.

In First World, the tenor never reuses a deleted Space key:

- A new private scene receives a fresh scene `rkey` and Space URI.
- Retired Space keys persist across restart, export and recovery; client-chosen
  keys cannot reuse them.
- Refuse deletion and recreation of the well-known `meta` and `members` Spaces
  at `self`; update their records in place instead.

Restoring the same logical Space from an owner export preserves its identity
and retired-key set, declares a new recovery epoch, and invalidates old reader
leases. Keys with uncertain history stay unavailable. A delayed deletion notice
names its retired URI and generation, so it cannot erase a replacement scene.
Never move content implicitly between public and private storage or widen its
audience. Ordinary private scenes expose their cast to World members through
role records; secret casts wait for a separate access extension.

### Use create-only author TIDs now; wait for upstream conditional edits

First World private scenes create posts the same way public `createPost`
already does (`appview::writes::post`):

1. Allocate an author-scoped TID in the AppView outbox and persist the
   `publishing` stage before calling `createRecord` on the author's Space repo.
2. If the PDS response is lost or ambiguous, read back that exact
   `(Space URI, author DID, collection, rkey)` and verify its contents before
   submitting `at.motet.pilot.play.submitAdmission` with the pinned `(uri, cid)`.
3. Reject a pre-existing conflicting record at that key instead of overwriting
   it or requesting admission for unknown bytes.

The tenor already enforces conditional Space writes (`SpaceWrite::swap`) for
World-authored records. Personal-PDS Space endpoints in the pinned
`atproto-pds` do not yet enforce `swapRecord` or `swapCommit` preconditions.
Rather than carrying a local `pds-rs` protocol fork that would break
[ADR 0017](0017-rust-pds-local-network.md)'s relay-only patch scope, First
World restricts personal Space writes to create-only records reconciled by
read-back. In-place private post edits and autosaved Space drafts wait for
upstream `atproto-crates` conditional Space writes and a coordinated workspace
pin update ([ADR 0004](0004-atproto-crates.md)).

### Verify records, then archive and project them

#### Verify a complete snapshot before using it

Start with bounded full STAR snapshots of each Space repo. Authenticate the
request to the repo owner, fetch its current KEM key, and verify the commit's
Space, repo, revision, MAC, every record, CID, lexicon schema, audience
references, and final set digest. Stage incomplete streams where readers cannot
reach them; never advance a checkpoint or expose partial state. Reject older
revisions and conflicting contents at the same revision.

Incremental sync may later apply operation pages to a staged copy of the last
verified set, verify the resulting digest against the authenticated final
commit, and fall back to a full STAR snapshot on `OplogGap`, missing values or
a digest mismatch.

A post becomes visible only through an exact World-authored admission in the
same Space and generation, ordered by recovery epoch and `place`. Never
substitute current record text for an admitted version. Former members'
admitted posts stay visible to the Space's current readers, while new edits by
former members are not admitted.

#### Store private content separately and encrypted

Keep private payloads out of the public archive log and public tables. Store
them under a separate object-store prefix with restricted credentials and
per-object authenticated encryption; wrap each object's data key under a
persistent archive master key held outside PostgreSQL and the bucket, binding
object identity, Space URI and generation in the AEAD associated data.

The fenced AppView archive writer remains the single source of ordering. Write
encrypted payload and evidence objects before appending their log reference,
and keep private prose, member names and scene titles out of log metadata.
Encrypt disks and restrict access for PostgreSQL projections and backups as
well.

#### Delete content without losing the evidence needed for replay

Separate erasable prose and media from replay evidence (admissions, version
identities, observed deletions and policy decisions). By default, deletion
removes the content and leaves a tombstone at its place; a World-authored copy
remains only under an explicit retention policy shown before joining. Removing
a member revokes future access without erasing their admitted posts. Space
deletion purges retained Space content and derived copies, keeping only minimal
erasure receipts.

For closed alpha and invite-only beta, handle erasure by deleting the live
payload object and wrapped key in S3, appending a tombstone event to the
archive, removing renders, search rows and caches, and expiring raw backups on
a short fixed lifecycle TTL. Never restore a backup older than that TTL, and
apply recorded tombstones before exposing a restored deployment.

When archive compaction and automated post-restore scrubbing ship, record
erased `(Space URI, generation, payload or record identity)` entries — without
prose — in an append-only `erasures/` prefix using `motet-log` create-only
segments protected by append-only bucket permissions (and optional object
lock). During `rebuild` or restore, read `erasures/` directly from S3 and drop
matching keys, objects and projections before swapping `projection_next` into
`projection`. Disclose the fixed backup retention window; soft deletion alone
is not erasure.

#### Rebuild projections from committed evidence

Apply private events through `projection::apply` in both live ingestion and
offline `rebuild`, bumping `PROJECTION_VERSION` and versioning the archive
envelope format with fixtures. Reconstruct candidate inventories and verified
sync checkpoints from committed archive evidence; store credentials, leases and
worker schedules in `service` migrations.

### Check each reader’s access without credential-mint churn

A Space sync credential authorizes the AppView to ingest a Space; it says
nothing about who may read cached projections. Identify every reader from the
authenticated AppView session, never from a query parameter or sync sponsor.

Keep a per-reader access **lease** (`ReaderLease` in
`appview::private_spaces::access`) for each `(reader DID, Space URI, generation)`,
backed by three mechanisms:

1. **Cached 1-hour sync credentials:** Space ingestion reuses its cached
   1-hour `SpaceCredentialGrant` and re-mints only near expiry or after
   revocation.
2. **Immediate central invalidation:** Persist per-Space and per-reader
   invalidation generations in shared service state across AppView instances.
   Increment the generation and drop affected grants immediately on
   authoritative denial, role or membership removal, Space deletion, or
   credential revocation. If a policy change's scope is ambiguous, invalidate
   every potentially affected lease in that Space.
3. **Lightweight stateless authority check on 60-second lease expiry:** Verify
   the member's Space OAuth consent when establishing access, and renew an
   active reader's lease when `DEFAULT_BOUND_MILLIS` (60 seconds) expires by
   sending a **stateless, non-logged** access-check query to the World's Space
   authority. The tenor evaluates `spaces::access` against the shard's current
   membership, roles, sanctions and Space grants on its read view without
   minting a P-256 binding key, calling the reader's PDS on every 60-second
   tick, or appending S3 log segments and SlateDB `IssuedCredential` rows.

Capture the monotonic serving clock at verification **start**, before any
network call (`ReaderLease::start_verification`), so network latency never
extends permission age. Install a positive result only if the invalidation
generation matches the one captured at start; an authoritative denial always
invalidates immediately. Discard all in-memory leases on restart or clock
discontinuity, and coalesce concurrent renewals per `(reader, Space)` with
bounded waiters and timeouts.

At output time, require a live session, a usable Space sponsor, the current
Space generation, and `Decision::Serve` from `spaces::serving::decide` within
`DEFAULT_BOUND_MILLIS`. Recheck `PrivateResponse::release` before each streamed
chunk or queued delivery, and close live SSE streams on invalidation. Filter
authorized audiences in SQL **before** counting, ranking or pagination across
pages, historical versions, media, exports, search and notifications. Set
`Cache-Control: private, no-store`, switch reader state on account switch, and
return uniform refusals that do not distinguish unknown private resources from
denied ones.

### Find missed changes and limit background work

Persist a bounded dirty hint before acknowledging `notifyWrite`. Advance sync
checkpoints only after encrypted objects, archive segments and projections
commit. Reconcile at startup, after notification gaps or outages, on membership
changes and on a periodic schedule by paging through the durable candidate
inventory independently of `listRepos` (both at the tenor for admissions and at
the AppView for projections).

A verified absence in a full STAR snapshot tombstones a known record, so a
former writer's deletion removes their post without waiting for a tenor
closing. Timeouts, `RepoNotFound` and transport errors keep the last verified
state marked stale rather than deleting it. If an `OplogGap` hides both a
deletion and a byte-identical recreation, mark the gap unresolved rather than
treating the earlier admission as covering an unobserved recreation. Bound
concurrent fetches, stream bytes, staging disk and retry rates; never drop
former writers when retry budgets expire.

### Rebuild without restoring access; recover without changing authority

Offline `rebuild` replays a fixed archive cut and the S3 `erasures/` log
without network access, side effects, usable credentials or live reader leases:
rebuilt private projections cannot serve anyone until live authority checks
succeed again.

Owner recovery imports an encrypted World export (privileged Space and
historical-writer inventory, generations, recovery epoch, authoritative
decisions and policy-permitted retained copies) onto a fresh tenor, rotates
keys, reacquires credentials and reconciles surviving PDSes. The AppView may
contribute archived evidence to an authorized recovery, never act as World
authority. Refuse World-issued `getDelegationToken` calls targeting remote
authorities before enabling private Spaces; self-hosted tenors acting as both
World authority and Space host remain supported.

## Rejected alternatives

- **App-only, owner-wide or World-wide read credentials:** bypass member
  removal and tie Alice's access to Bob's session.
- **Poll `getSpaceCredential` every 60 seconds per active `(reader, Space)`:**
  generates a P-256 binding key, calls the reader's PDS, and appends a durable
  tenor S3 log segment and SlateDB credential row on every 60-second tick. A
  stateless, non-logged authority access check enforces the same 60-second
  bound without write amplification.
- **Maintain a local `atproto-pds` fork for `swapRecord`/`swapCommit` Space
  writes:** creates a private protocol dialect and violates
  [ADR 0017](0017-rust-pds-local-network.md)'s relay-only patch boundary, when
  First World private posts only need create-only author-scoped TIDs with
  read-back reconciliation.
- **Use cached membership projections to authorize live reads:** sync lag or an
  offline rebuild could serve a removed member.
- **Treat notifications or `listRepos` as a complete inventory:** misses first
  posts during 24-hour outages and deletions by former writers.
- **Put private snapshots in public `SpaceRecordEvent` entries, or skip
  object encryption and `erasures/` scrubbing:** leaks private records to
  public consumers or resurrects erased prose after backup restores.
- **An off-box witness service, hash chain and separate administrative bucket
  for erasures:** defends against a hostile multi-account operator rollback
  when Motet is the operator, while adding a live network dependency to
  deletion and restore. Append-only S3 permissions on `erasures/` plus a fixed
  backup TTL prevent accidental restore rollback without an extra service.
- **Treat STAR MACs as permanent public author signatures, or start with
  incremental sync before full-snapshot verification works.**

## Owner decisions before acceptance

1. Approve direct member delegation, Space OAuth re-consent, and stopping Space
   service when the last usable sponsor session disappears.
2. Approve refusing World delegations to remote authorities, and deferring
   secret casts and cross-group delegation past First World.
3. Confirm the 60-second reader lease bound (`DEFAULT_BOUND_MILLIS`), backed by
   cached 1-hour sync credentials, immediate central invalidation on observed
   events, and the tenor's stateless, non-logged reader access-check query.
4. Choose archive key custody, fixed backup retention TTL (for example 14–30
   days), quotas and retention disclosure; ship alpha/beta with live S3
   object/key deletion and archive tombstones, adding the append-only
   `erasures/` log before compaction or automated restore scrubbing.
5. Choose the periodic Space reconciliation interval (starting from five
   minutes) and outage recovery target after measurement.
6. Confirm private-alpha release gates: tested encrypted owner export/restore,
   alpha migration rehearsal and participant risk disclosure.

## Revisit when

Revisit when Spaces reaches its reviewed upstream release, `atproto-crates`
ships conditional personal-PDS Space writes (`swapRecord`/`swapCommit`) and
portable member-authenticated delegation, or private snapshot sizes justify
verified incremental sync. Implementation slices and test obligations live in
[the private Spaces plan](../architecture/private-spaces-plan.md).
