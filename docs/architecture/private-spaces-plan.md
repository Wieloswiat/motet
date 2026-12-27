# Private Spaces implementation plan

This sequence implements proposed [ADR 0022](../adr/0022-private-space-ingestion.md);
it is a plan, not a report of completed tests. Accept ADR 0022's owner
decisions before enabling private data, and keep the public journey working
throughout.

The [upstream public beta](https://atproto.com/blog/the-spaces-public-beta-is-now-live)
changes which personal PDSes can participate, not which data Motet may serve.
Test with existing accounts on Spaces-capable PDSes; keep unsupported accounts
on public paths. Before implementing group discovery or policy writes, use
[ADR 0028](../adr/0028-atmosphere-groups-beta.md) to distinguish the beta
`org.atgrp` contract from the legacy records still hosted by the tenor.

Each slice owns a testable boundary. Update [testing.md](../testing.md#acceptance-tests)
only when the named real tests run and pass. Paths below without a prefix live
under `crates/`.

## Starting a new members-only World

The tenor’s `reserveMembersWorld`, `createMembersWorld` and `openMembersScene`
methods require either [invited mode](#private-play-for-invited-players) or
`MOTET_TENOR_MEMBERS_WORLD_WRITES=true` on an isolated loopback listener.
Do not combine the two modes. Each method requires its own service
token; opening a scene also checks the actor’s current signed grant. These
methods do not enforce Motet’s browser backup or consent steps for callers using
a different client.

In an isolated test stack, enable the loopback setting above and the
AppView’s `MOTET_APPVIEW_PRIVATE_CONSENT_PDS` for the approved
personal PDS and authorization-server origin. The signed-in web flow also
requires its own server-side opt-in. `getMembersWorldCreationCapability` reads
only the current AppView browser session: it does not refresh the account,
start consent, issue a token, or test whether the tenor is reachable. Disabled
or unsupported accounts receive `available: false`; a session or service
failure is not a feature decision. An older AppView without the method does
not enable the browser control.

The controlled browser uses `stageMembersWorld`, `getMembersWorldAttempt`,
`finishMembersWorld`, and `reenterMembersWorld`. If consent needs a redirect,
the reply contains `authorizeUrl`; otherwise that field is absent. Only a
created receipt followed by successful owner reentry with a current member
grant returns a member receipt. Neither receipt grants management rights or
makes the World discoverable via the public World page.

The controlled AppView can stage an opening with a title, up to 99 other
players, 100 character assignments, an optional label and a suggested turn
length. If absent from the cast, the opener goes first. For ordered scenes,
preserve the submitted order and require `memberOrderedTurns` from the host.
For assignments, require `memberCharacterCast`. Neither grants permission.

After trimming, the title must contain 1 to 120 extended grapheme clusters
and fit in 1,200 UTF-8 bytes. The browser checks both limits before review.
The AppView checks them before staging and again before sending to the tenor.
Reject an overlong title even on retry. Never truncate it.

The player opens the scene explicitly by opaque attempt ID. The AppView
stores the sealed request, not another tenor receipt. A staged draft expires
in 30 minutes or with its original browser session, whichever comes first.
Once it may have been sent, its exact request can be retried under that session
until the session expires. The same operation ID goes to the same World each
time, and the tenor checks the actor’s current opening role before returning a
receipt. A receipt names the new Space and generation; it gives no reader or
posting permissions.

The limits are per browser session, not per account: eight unsent drafts, 128
live attempts and 8 KiB of sealed data per attempt (14 KiB with character
assignments). A full session refuses new drafts rather than evict an uncertain
send. Each stage request clears at most 64 expired rows. Expired attempts
cannot be replayed. A new login cannot take over an earlier attempt.
An expired or missing attempt is not evidence that no scene was opened.

Scene readership is fixed by the reservation and is separate from profile
visibility. Only the original owner can finish with the unchanged signed PLC
operation. The owner’s private rotation key stays on their device. The create
receipt records the initial scene-read policy; the signed roster is available
to the owner at the known World DID. PLC, DNS and public identity events can
still reveal that the World exists. A public profile stays public if selected.

Private reservations use a version marker that older tenor binaries cannot
interpret as public. Their expiry index is separate so an old binary can keep
sweeping unrelated public drafts. Each sweep limits work separately for each
index. It sets aside unreadable or inconsistent entries without freeing their
handles or deleting their keys, and logs counts without identifying details.
Before reverting
an enabled test deployment, stop private requests and preserve the reservation
state and keys. Resume unfinished private requests with a supporting binary;
never translate those drafts into public reservations.

If the original login disappears after an attempt may have reached the tenor,
`getMembersWorldCreationReceipt` accepts only the original owner’s current
service token and the exact reservation, DID, and signed-operation fingerprint.
It can report a locally stored signed intent or a completed creation. `submitted`
does not say that PLC accepted anything; the lookup never contacts the World’s
PLC entry or resumes creation. A creation receipt does not establish current
World membership. Receipt recovery depends on the tenor’s own persisted
reservation and World identity; an owner-key backup alone cannot restore them.

## Switching an existing World to members-only

Keep the same World and its history. Once Motet confirms the switch, its player
pages and AppView APIs must hide formerly public scenes and posts from
signed-out readers and nonmembers, including in search, cached responses and
exact-version lookups. Members keep access only to scenes they may read.

The switch does **not** make old ATProto records private. Before the owner
confirms, tell them that anyone can still download previously published records
from public ATProto endpoints, including those Motet operates. Copies already
held elsewhere cannot be recalled. Do not rewrite signed history or filter blocks
out of public repo exports to simulate a takedown.

Test both sides with the same previously public scene. After confirmation,
its bookmark, listing and AppView URI/CID lookup must reveal neither title nor
posts to a nonmember, while an authorized member can still read its history.
The old public record must remain downloadable through a Motet-operated
protocol endpoint. Repeat after rebuilding the AppView: replay must not restore
public player access. New members-only posts must never reach a public repo
or firehose.

The tenor’s internal start operation freezes new scene changes and admission
decisions, including deletion decisions that would create a new public closing.
Earlier decisions can still publish to their original destinations. The cutoff
records the initial public repo head and the first publication position outside
that drain; the initial head is not the final head. The World is **Closing**, not
members-only. Its profile and public records remain readable as before, and the
operation is not exposed as a World setting.

Before Motet can confirm a switch, it must finish the drain, enforce the new
read audience on old links and rebuilds, and preserve authenticated deletion
or suppression evidence for the frozen history. The start operation does not
provide that restricted evidence path, and it must not write new public metadata
to stand in for it. Previously published external copies cannot be recalled.

## 1. Bind a reader lease to its audience and invalidation generation

**Size:** about one agent-day (pure `ReaderLease` and `PrivateResponse` now
live in `appview/src/private_spaces/access.rs` and `appview/tests/private_access.rs`).

**Scope:** wrap `spaces::serving::decide` in a reader lease bound to
`(reader DID, Space URI, generation)`, verification start clock, expiry and
invalidation generation. Guard private bytes behind `PrivateResponse::release`
so no caller can emit private output without a live permit; keep production
private routes disabled. `ReaderLease` consumes an abstract `VerificationResult`
and start timestamp so the stateless authority check in slice 2 plugs in
without changing freshness or invalidation semantics.

**Acceptance:** supplies the local contract for "Revoke Alice while Bob keeps
the credential alive" and "The same CID in two Spaces"; neither row closes
until slices 2–4 exercise real credentials, storage and routes.

**Property test:** arbitrary check, invalidation and delayed-response
interleavings never install a grant started before an invalidation, and Bob's
events never alter Alice's verdict.

**Integration test:** drive Alice, Bob and an anonymous caller through the
in-process response boundary; only the permitted `(reader, Space, generation)`
receives bytes, never the sync sponsor or another Space. **Running stack:** no.

## 2. Cache 1-hour sync credentials, add stateless reader checks, and discover a private World

**Scope:** use the AppView's serialized OAuth client for direct member-PDS
`getDelegationToken` and client attestation. Cache valid 1-hour
`SpaceCredentialGrant`s per Space (`SPACE_CREDENTIAL_TTL_SECS`), re-minting
near expiry or on `401`/`CredentialRevoked` with fresh assertions and sealed
P-256 binding keys. Add a lightweight **stateless, non-logged** reader
access-check query on the tenor (evaluating `spaces::access` on the shard's
read view without minting binding keys or writing S3 segments or SlateDB
credential rows) to renew expired 60-second `ReaderLease`s, alongside central
invalidation generations updated immediately on observed role, membership,
Space-deletion or revocation events. Discover `members` and its Space index
without a public declaration. Enforce permanent Space-key non-reuse across
restart and recovery, refuse deletion of well-known `self` Spaces, and refuse
World-origin delegations to remote authorities.

The tenor's `at.motet.pilot.tenor.checkReaderAccess` checks an explicit member
read grant and returns the current Space generation. A member service token
identifies the member, not the OAuth client, so the query refuses every Space
with an application allowlist. It does not replace credential minting, renew
an AppView lease on its own, or serve private records.

**Files:** `appview/src/private_spaces/{credentials,discovery,access}.rs`;
`appview/src/auth/{pds,store,mod}.rs`, config and `service` migrations;
`tenor/src/spaces/{http,credentials,mod}.rs`, store keys and Space creation
paths; AppView and tenor integration tests.

**Acceptance:** extends "Revoke Alice while Bob keeps the credential alive",
"Use a fresh member service token after their role is removed" and "A client's
credential and KEM share authenticate the World's exact STAR records, never
another Space", plus a new row for private-World discovery without a public
declaration.

**Property test:** randomized role removals, sync-credential renewals and
stateless reader checks never grant access after removal commits on the shard.
Bug: caching an access verdict outside the shard's current role state or
letting an older check clear an invalidation.

**Integration tests:** with real PDS OAuth and tenor keys, discover a private
World with no public declaration, mint a 1-hour sync credential through Alice,
remove Alice, and switch sync sponsorship to Bob. Verify that repeated
60-second reader-lease renewals hit the stateless authority check without
appending tenor S3 log segments, SlateDB `space_credential` rows or new PDS
delegations, and that Alice's stateless check fails immediately after removal
while Bob's succeeds. Attempt a remote World-origin delegation and assert
refusal. Delete a scene Space, create its replacement at a fresh URI, and
verify retired keys stay rejected across restart. **Running stack:** yes for
PDS/OAuth/tenor and PostgreSQL; pure model tests need none.

## 3. Archive a verified private snapshot without exposing partial data

**Scope:** fetch bounded full STAR snapshots from the World's and members'
Space repos; verify commit MACs, KEM shares, record CIDs, lexicons, audience
references and final set digests before committing. Write per-object AEAD
ciphertexts and wrapped keys to a private S3 prefix before appending fenced
archive log references, and apply private projection tables through
`projection::apply` (`PROJECTION_VERSION` bump). Expose no private API routes
yet.

**Files:** `appview/src/private_spaces/{sync,archive}.rs`;
`appview/src/{archive,event,indexer}.rs`, `projection/{mod.rs,schema.sql}`;
`service` migrations for keys and checkpoints;
`appview/tests/private_ingestion.rs` and archive fixtures.

**Acceptance:** covers the storage half of "The same CID in two Spaces", adds a
private sync-checkpoint case beside Tap's redelivery row, and adds a row
proving tampered or truncated STAR streams never project partial state.

**Property tests:** permuted and duplicate verified batches converge to the
same projected versions; tampering with any byte, path, Space URI or final set
digest aborts the snapshot before commit.

**Integration tests:** inject faults after ciphertext upload, archive append
and projection commit against PostgreSQL and S3; restart leaves either the
complete snapshot or none. Store identical record bytes in two Spaces, erase
one Space's key and ciphertext, and verify the other remains readable only in
its own audience. **Running stack:** yes for S3/PostgreSQL and STAR HTTP.

### Keep pending author prose out of storage

A complete authenticated author snapshot records the exact set and its
removals, not the contents of any post. The encrypted archive evidence names
only record pins and the previous and current author heads. Keeping a body
requires a separate archive entry: the exact author pin must still be current
and have one definite, unclosed World admission in the same scene generation.
That entry records both observed repo heads. It does not advance the author’s
revision. Replay checks these facts in archive order and never fetches a body.

A controlled read plans one page from at most 512 distinct World decisions,
with one extra row to detect overflow. Plan up to 16 places in order. Stop
before a fifth author needs checking. The planner uses the first excluded
place only to detect another page. It never loads that candidate’s body.

The response can contain fewer places than planned. The scene and raw
records must fit in 1 MiB. The encoded JSON must also fit in 1 MiB after
escaping. If necessary, shorten the page and continue after the last place
actually returned. If even the first record cannot fit, refuse the page
rather than skipping it.

One 40-second deadline covers the request, without upstream retries. Rechecks
use the pinned page and scoped repo heads, not a second decision search. For
retained posts, a newer author revision requires a fresh verified snapshot.
Reject an older revision or a different digest at the same revision.

Retention has a separate limit of 16 attempts. For each attempt, V3 planning
and apply can each reread up to 513 decision rows, in addition to the initial
page plan and the bounded checkpoint and pin checks. These limits do not
bound total physical reads.
A retained pin reads its existing body. A missing or damaged body or wrapped
key means unavailable, not erased. An observed removal permanently suppresses
that scoped address, even if identical bytes return. Intentional erasure would
need its own durable record and recovery policy; this archive format does not
implement it.

The coordinator rechecks touched author heads and the prepared page before
its final World and reader checks. Changes after those checks can still race
output. If a reader disconnects after an archive append has started, that append
and its projection update finish; the request does not release a partial page.

Public V1 segments and private V2 evidence remain readable. V3 uses a separate
sealed evidence format; an older AppView cannot replay it. Protected V2 author
bodies remain historical and are not adopted or served by the new reader.
World snapshots still use V2. Rebuild the derived schema with ingestion stopped;
this is not a procedure for recovering a production private archive after loss.

## 4. Read and write one private scene end to end

### Private play for invited players

The OVH overlay sets `MOTET_INVITED_PLAYER_PDS` to the same HTTPS origin
for AppView and tenor. It must also be the signup and private consent provider.
This mode rejects the isolated stack's switches and private network access.
It relies on the PDS requiring an invitation and refusing account migrations.

A DID document can point at any PDS. For a private action, tenor resolves
the document without using its usual five-second cache. It checks the endpoint
on the document used to verify the service token and asks the player PDS
whether the account is active. It checks invitation targets and delegated
readers too. Generic Space management cannot change a private World's roster
or cast. Public Worlds still accept players from other providers.

A protected World does not accept sync callbacks. Readers request current
state instead. Tenor discards queued sync updates for these Worlds but still
sends revocations. After replay, a shard with protected Worlds cannot start
with private play disabled. The isolated loopback modes remain explicit.

The [OVH runbook](../../deploy/k8s/README.md) covers ingress, the separate
protected store and the order of deployment. These checks do not convert
existing Worlds or replace explicit consent to read or post.

### Run the controlled reader in an isolated stack

`--members-play` (or `MOTET_MEMBERS_PLAY=true`) enables the AppView
continuation and reader and, separately on the tenor process, the existing
hosted holder verdict. Both processes must bind to loopback when enabled. This
restricts the listeners, not proxies; run this only in an isolated test stack
with a trusted local HTTPS proxy and an explicitly approved consent provider.
This does not enable private World writes, widen consent, or change either
server's default deployment. The web adapter also has its own server-only
`MOTET_WEB_MEMBERS_PLAY` guard. Set the AppView's ordinary HTTP request timeout
explicitly to at least 45 seconds for this stack; the scene coordinator keeps
its 40-second refresh limit.

Use a separate S3 bucket and dedicated credentials restricted to that bucket.
`MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG` points to a file such as the following in
the test stack (replace the dummy credentials):

```json
{
	"endpoint": "http://127.0.0.1:9010",
	"bucket": "motet-private-local",
	"accessKeyId": "members-only-local-id",
	"secretAccessKey": "members-only-local-secret",
	"region": "us-east-1",
	"allowHttp": true,
	"masterKeyFile": "private-master.raw",
	"namespaceFile": "private-namespace.raw"
}
```

Generate the master and namespace independently as 32 raw bytes each. Keep
them stable, back up the original values off-node, and keep the JSON and key
files private (for example mode `0600`, not in Git). Relative key paths are
relative to the JSON file. Plain HTTP is permitted only with `allowHttp` on
an explicit loopback IP endpoint, independently of federation settings. The
ordinary archive's credentials are never reused for the restricted bucket.
Verify ACL isolation in the stack as well; distinct names do not prove that
an operator set the bucket policy correctly.

The protected store is attached to the archive before AppView starts its one
writer. Use the same JSON, namespace and master for offline `rebuild` with
serving stopped. Missing bindings never fall back to the ordinary store. A
public-only stack without the controlled flag and protected file needs no
private deployment secrets.

The browser requests one page with `readMemberScene` (same-origin POST,
original cookie and sealed read choice). The page includes the scene title
and ordered places. A released post identifies the author by repository DID
and can include a timestamp and the World’s roll. A withheld place reveals
none of these. The numeric continuation is a page position, not an identifier
or a grant. The response omits record paths and scene totals. Both success
and refusal use `private, no-store`.

**Scope:** open one Space per private scene cast using the tenor's conditional
World Space writes (`SpaceWrite::swap`). Publish player posts to the author's
personal Space repo using **create-only author-scoped TIDs with read-back
reconciliation** (matching public `createPost`: persist `publishing` before
`createRecord`, read back and compare on an uncertain PDS response, then call
`at.motet.pilot.play.submitAdmission` with the pinned `(uri, cid)`). Conditional
personal-PDS Space edits (`swapRecord`/`swapCommit`) wait for upstream
`atproto-crates` support rather than a local `pds-rs` fork; unsupported
in-place edits and drafts in a Space stay disabled. A protected draft lives
in AppView service storage, not a Space. Project exact admitted versions and
serve private scene routes through `PrivateResponse`, filtering
authorized audiences in SQL before counting or paging and keeping public routes
public-only.

For a browser read the AppView uses the reader's own app-attested Space
credential. It checks the current generation before staging and checks the
World commit, reader and grant again before release. The reader also supplies
the sync credential here. The 60-second lease starts before verification and
applies to one request. It does not revoke material in an open tab. Both
modes use these checks.

Each AppView scene runtime allows one refresh at a time. Scene reads,
progress requests and draft actions share the same queue. Up to four
requests can wait in arrival order for at most two seconds. That wait
counts towards the 40-second request deadline. A full queue or expired
wait means temporary unavailability, not an empty page. Cancelling a waiter
frees its place. An archive append already in progress keeps the active
slot until it finishes, even if the browser disconnects.

The controlled browser bridge keeps one pending scene choice per original
AppView session in PostgreSQL. AppView stores the verified choice sealed and
returns only an opaque ID, purpose and status. Status is read-only. Consent,
cancel and post permission compare what the browser actually displayed. A
cancelled or expired choice cannot change a newer grant when its OAuth callback
arrives. The callback never opens, reads or posts to a scene.

An opening claim and a provider callback each have at most two minutes.
Selecting a scene or attaching a verified opening receipt gives the player
up to two hours to read and write, never past login expiry. The choice does
not grant access. AppView checks current permissions on every read and send.
After expiry, a player can copy their unsent text or discard it. Motet does
not transfer it to a new scene.

The opener can select the verified opening result without reading the roster.
If saving the choice fails after a confirmed open, the scene is still open.
The saved choice cannot extend the original window and contains no prose or
credential key. Losing it requires explicit selection again.

The internal private post adapter keeps an accepted attempt's exact destination,
record key, timestamp, and expected CID under the original browser session. It
never stores draft prose, including in the private archive. The composer keeps
unsaved text only in memory. Tab storage can hold opaque attempt IDs by
account for opening and posting, not prose or a scene key. An explicit retry
can check whether the author's original PDS has the exact version and ask
the tenor for the same admission. It cannot create a record without the original
text. A miss does not prove a disconnected PDS request cannot still commit. An
explicit resend must use the same text and create-only key on the original PDS.
The adapter limits each session to 128 accepted attempts and keeps their IDs until
that session expires, so a replay cannot silently become a new post. A saved
admission gives the author a place, not proof of publication. An explicit
retry uses the same operation and exact post reference, without retrieving
or submitting the draft again.
Only affirmative publication for the same place adds `published: true`.
Reading the post still needs a current reader grant and matching archive data.

Checking that a scene is open and that the author is in its cast does not reserve
permission across an external PDS request. A permission change can leave the
version in the person's private Space repo without admitting it. Report saved,
awaiting admission, and admitted separately; if an earlier decision cannot be
confirmed, do not claim that it was refused. A private submit reply can also
confirm that the exact World-owned admission already committed in its intended
Space. The tenor completes only that operation and does not wait for other
queued decisions. If it cannot confirm publication, the admission decision
still stands. Publication does not authorize a reader or replace verification
of the current World and author versions.

**Files:** `tenor/src/{admission,publication,scenes}.rs`,
`tenor/src/spaces/{access,http,mod}.rs`; `appview/src/{api,outbox}.rs`,
`writes/`, `private_spaces/`, projection schema; private scene lexicons and
generated types; web scene route/composer and Playwright private-scene journey.

**Acceptance:** closes the private scene journey for "Remove a player while
their post is in flight", "Revoke Alice while Bob keeps the credential alive"
and "The same CID in two Spaces", plus a private counterpart to "Public scenes
show only exact World-authored admissions, in place order". Personal-PDS
concurrent edit preconditions in "Two clients edit a private record on the
hosted PDS" remain deferred until upstream `atproto-crates` adds Space swap
conditions (World-side conditional Space writes are already tested in
`tenor/tests/world_spaces.rs`).

**Property tests:** cross-repo delivery permutations produce identical admitted
places per `(Space URI, generation)`; cast removal before shard commit refuses
admission while removal after commit preserves historical posts and refuses new
ones.

**Integration tests:** inject a lost PDS `createRecord` response on a private
post and verify read-back reconciliation admits it once without duplicating the
TID, while a conflicting pre-existing record at that key is refused without
overwrite. In Chromium against the production web build, verify Alice and Bob
read the private scene, an outsider sees no title, count or prose, removing
Alice cuts off her reads immediately on observed removal and within 60 seconds
when unobserved while Bob keeps syncing, a delayed pre-removal check loses to a
cross-instance invalidation generation, and nothing private reaches the public
firehose or public API. **Running stack:** yes.

### Returning to a members-only World

This path uses the same default-off controls as the reader. It is not general
Space ingestion. See [ADR 0037](../adr/0037-members-only-play.md).

**Table access.** `memberOverview`, `memberLore`, `memberAway` and `memberTurn`
are same-origin browser POSTs. Match `actor` and `X-Motet-Account` to the
active session. Ordinary login requests each corresponding `play` method
separately with `aud=*`. A missing permission needs renewal. A private
approval replaces the previous Space scope and cannot add missing methods.

Use a new service token for the exact method and World on the configured
tenor, even to retry. Check the session and grant before sending and before
releasing the result. The tenor checks current membership and roster read
access on the shard. This check is not OAuth consent to fetch the roster.
Overview accepts either a World or a ready scene choice. Return the World’s
player-facing details to every current member, not the GM settings record.
The AppView checks the fields, account and World before releasing them.
For private turns and Away, the tenor includes the authenticated `actor`
in its reply. The AppView verifies and removes that field before returning
the result to the browser.

Turns require a ready choice and current scene access. Neither a turn nor
the overview grants posting rights. The shard writer checks the cast, World
roles, roster and scene read grants, and Away status without making network
calls. A turn choice does not confirm that the player’s PDS account is active.

**Choosing a scene.** After roster approval, `resumeMemberRoster` returns
only the selected World. It needs the matching attempt, browser account and
grant generation. It cannot restore an older grant. `memberSceneDirectory`
uses the member's exact roster approval to list up to 16 index entries
under a 12-second deadline. The AppView verifies each record against its
listed CID and checks that the roster head did not change. Even an empty
page can have a continuation.

The opener can share `motetDirectoryLabel` with all current members in the
signed index. Never copy the title automatically. Members can still choose
scenes with missing or duplicate labels. Each entry has
a short display code for this session, not a key or link. To select, send the
opaque choice and the cursor used to load that page. The AppView checks the
session, actor, World, roster head and page again. Restart listing after a
change. Listing never requests scene access. The earlier single-page
`memberSceneContinuation` selector still requires a complete roster and,
for multiple scenes, a unique label.

**World changes.** For these methods the AppView reports a `401` from the
tenor as `403 Forbidden`. If the reply is lost or the final access check
fails after a successful write, report `UpstreamFailure` instead. The
write may have committed. Retry with the same operation ID and input.
The tenor returns current turn and Away status on an authorized retry.
Archiving freezes turns and allows players to clear Away, not set it.
Only a list request returns other players’ notes (up to 256 entries).

The Lore tree holds up to 128 live pages. A search checks titles and bodies,
not receipts or old versions. A result includes the tree and at most one
full page (16 KiB of prose, eight facts, 16 related pages). Changes must
avoid broken links and parent cycles. Archiving blocks edits, including
retries. Deleting a page removes it from the live tree, not earlier shard
log segments.

**Reading progress.** `memberProgress` accepts `status` or `mark` for the
selected scene. Both check the reader and current World snapshot under a
40-second deadline, without fetching author prose. A mark must name a
retained place or a tombstone. Only an advance updates it.
Before commit the AppView checks the session, grant generation, choice and
expiry again. A late request cannot rewind another device. Resuming starts
after the saved place. Fetch previous pages again rather than showing an
old copy of a withdrawn post.

**Protected drafts.** `memberDraft` is a same-origin browser POST. Check the
active account against `actor` and `X-Motet-Account`. Every action requires
the exact ready posting choice (`id`) and a live scene access check. The
choice belongs to this session. It does not identify a saved version.
Archiving blocks saves. Getting or deleting a draft still requires a
posting choice and current read access. In an archived World, load the saved
copy only on request. Show it as read-only, separate from paused edits. Ask
before deleting it.

- `get` returns `id` alone if absent. Otherwise it also returns the exact
  `body` and a `revision` UUID.
- `save` takes nonblank prose up to 65,536 UTF-8 bytes. Preserve whitespace
  and markup. Omit `revision` to create only. To replace, supply the current
  revision. Return `id` and the new revision, not the text.
- `delete` requires the current revision. Return only `id`.

Recheck the revision under a row lock, even on `get`. Return `409 Conflict`
if the draft changed or a create would overwrite one. After a conflict or
lost reply, request the current draft and compare before changing either
copy. Never retry with a newer revision without asking. A draft has no post
CID, character, lane or roll. Posting does not consume the draft. Post
recovery uses the original attempt.

**Storage and restore.** Migrations `0020_members_scene_progress.sql` and
`0021_members_scene_drafts.sql` add separate service tables. Each uses a
keyed lookup of player DID, Space URI and generation. Encrypt the mark in
one table and the prose and revision together in the other. Keep draft
text out of logs, browser storage and the archive.

Both survive sign-out and projection rebuild. The archive cannot recreate
either. Back up the AppView session key and tenor master key separately
from the data. Restoring old service state can lose a newer mark or draft,
or bring back a deleted draft. Check for these changes before serving data.
Keep private play off until the host can verify current membership, grants
and scene generations. Neither a mark nor a saved draft authorizes access.

## 5. Reconcile missed first writes and former writers' deletions

**Scope:** maintain durable candidate-repo inventories at both the tenor and
AppView from membership/access history, admissions and observed writers,
including never-writers and former writers. Persist dirty hints before
acknowledging `notifyWrite`, and run bounded startup, gap, membership-change
and periodic sweeps using verified full STAR snapshots (adding incremental
`list_repo_ops` only with final set-digest verification and STAR fallback).

**Files:** `tenor/src/spaces/{reconcile,notify}.rs`, store keys and admission
paths; AppView private reconciliation worker, `service` migrations and
checkpoint projections; `acceptance/tests/private_reconciliation.rs`.

**Acceptance:** closes "First private post during a 24-hour notification
outage" and "Former member deletes a private post", and extends "Stop the tenor
while players post, then restart" and observed "Delete and recreate byte for
byte" to private Spaces.

**Property tests:** arbitrary edit, delete, removal, notification-drop and
restart schedules converge; transport failures mark state stale and never
tombstone records as verified absence does.

**Integration tests:** drop all `notifyWrite` calls across a simulated 24-hour
clock jump, publish a first private post and call `submitAdmission` (or sweep
the Space), and verify single admission; remove the author, delete the post on
their PDS, and reconcile to a tombstone without revoking remaining cast
members' access. Exercise `OplogGap`, digest mismatch and unreachable PDSes.
**Running stack:** yes (with an injected clock, never a real 24-hour sleep).

## 6. Enforce revocation and erasure on every output, including rebuild

**Scope:** gate every enabled private output (versions, media, exports, search,
SSE and notifications) through `PrivateResponse` and SQL pre-filtering, keeping
unimplemented channels refused. Delete live S3 ciphertexts and wrapped keys on
erasure, append archive tombstones, and maintain an append-only `erasures/`
prefix (`motet-log` create-only segments in S3, with no off-box witness
service) that offline `rebuild` reads directly from object storage and applies
before swapping `projection_next` into `projection`.

**Files:** `appview/src/private_spaces/`, `appview/src/{api,archive,event}.rs`,
`projection/`, output workers and `service` migrations;
`appview/tests/private_rebuild.rs`, output-boundary tests and browser
account-switch tests.

**Acceptance:** closes "Remove a member, then rebuild" and "Rebuild with no
network after compaction and erasure", and closes "Search with matching private
documents" once private search ships.

**Property tests:** replaying any older archive cut against the current
`erasures/` log never resurrects erased prose and never erases an identical CID
in another Space; unauthorized documents never alter an authorized reader's
page sizes or counts.

**Integration tests:** remove Alice, drop projections, cut network access and
run `rebuild`; Bob's history rebuilds offline with zero active leases, and on
reconnect only Bob regains access. Restore an older PostgreSQL and archive
snapshot beside the current `erasures/` prefix, run offline `rebuild`, and
assert erased prose stays absent from SQL, render caches and responses.
Exercise account switching, SSE termination on invalidation, and media/version
routes. **Running stack:** yes.

## 7. Recover a private World without the old tenor

**Scope:** write a dedicated owner-export ADR, then implement encrypted World
exports (signed manifests, privileged Space and historical-writer inventory,
recovery epoch, authoritative decisions and policy-permitted retained copies,
separate from the browser rotation-key backup). Import onto a fresh tenor,
rotate keys, reacquire Space credentials without former authors signing in, and
reconcile surviving PDSes and authorized AppView archive evidence while keeping
unresolved admissions and possibly spent roll slots frozen.

**Files:** tenor export/recovery modules, store/shard/publication integration,
owner-export lexicons and generated code, AppView recovery-evidence endpoint,
web recovery flow, and `acceptance/tests/private_recovery.rs`.

**Acceptance:** closes "Recover a private scene with former members' posts",
"Recover with the old tenor and an author's PDS gone" and "Restore from an
export after readers saw lost admissions" (dice recovery rows close once live
dice issuance and export ship).

**Property and integration tests:** restoring an older export advances the
recovery epoch, never reuses old places or resurrects erased records, recovers
former members' permitted copies when both the old tenor and author PDS are
gone, and denies removed readers and pre-recovery credentials. **Running
stack:** yes, against isolated test storage.

## Release gates

- Disclose how long backups can retain personal marks and drafts. Check the
  service tables and keys in a restore drill. Reading a scene must not save
  a mark. Typing must not save a draft.
- Closed alpha and invite-only beta may launch with live S3 ciphertext/key
  deletion, archive tombstones, a disclosed fixed backup TTL and a restore
  checklist, before slice 6's `erasures/` compaction log lands; never restore
  backups older than that TTL.
- Measure both the five-minute Space reconciliation interval and the 60-second
  stateless reader-lease check under load before advertising targets.
- Real private alpha play still requires Space OAuth re-consent, tested
  protected backups, owner export/restore, alpha migration rehearsal and
  explicit invitation risk disclosure.
