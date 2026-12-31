# Architecture overview

This is the map from Motet's design to its code. The background research and
motivation live in [the backend plan](../plan.md); the active architectural
decisions live in [the ADRs](../adr/README.md). This describes the source,
including the [January playtest candidate](../../deploy/k8s/README.md#january-playtest-candidate),
not the version running on motet.at.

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
  sends public posts and edits to PDSes and `play.submitAdmission` to tenors.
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
  still finishes it. Retry with the same operation ID, unchanged input and a
  fresh service token. Retries for membership, applications, character listings,
  members-only cards and Lore, turns, Away and World archiving or reopening check
  current access and state, not just the original receipt.
- **Workers**: `motet-render-worker` (`crates/render`) compiles untrusted Typst
  in a separate, restricted process, applying hard-ceiling OS `rlimit`s and a
  bounded `stdin` cap before reading or parsing the job
  ([ADR 0008](../adr/0008-rendering.md),
  [ADR 0027](../adr/0027-typst-rendering.md)). General image proxying and
  World exports come later. Signed-in players can preview a public post or
  draft. The worker and browser accept only text and a short list of semantic
  elements, without attributes. An unsupported post stays readable as
  source. The AppView runs one preview at a time and does not cache its input.
- **The web app** (`apps/web`) gets play data from the AppView. Home discovery and
  `/search` use public projections. `/settings` separates public profile
  edits, account settings and browser preferences. [Working screens](../screens.md)
  use real records, not the sample data at `/design`
  ([ADR 0020](../adr/0020-appview-backed-web-screens.md)). The public scene
  reader uses the World returned by `getScene`. Reading does not wait for
  `getSceneControls`. The browser applies a late permission result only to
  the same visit and account. A failed check leaves editing unavailable.
- **World appearance**: the web app compiles the projected public theme for
  the first paint. A theme can specify colours, typography, layout and
  ornaments, not arbitrary CSS, external images or uploaded backgrounds.
  `lexicons::world` and the web app check the allowed fields and limit
  custom ornaments to bounded path data. Reader cookies supply browser
  defaults and overrides keyed by World DID. A World cannot undo a reader’s
  plain display or reduced decoration. `rememberTheme` reuses the last
  compilation in a mounted layout or card while the theme, reader options
  and media settings match. In the embedded
  [Theme Creator](../../apps/theme-creator), **Apply** returns a theme to the
  settings form in the same browser. Only the settings save can publish it.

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
     both caller kinds directly. For browser sessions, `getSession` uses the
     handle from the grant rather than resolving it on every page load.
- **Sign-in suggestions**: as the player types a handle, the browser calls
  `POST /oauth/sign-in-hints` without credentials. Motet searches its public
  profiles from two characters. From three, the AppView also sends the
  prefix to Bluesky’s public account search, without cookies or a return
  path. The browser skips common code and app password formats and keeps
  prefixes ending in `.test` local to Motet. Each source has a separate
  concurrency limit and a three-second deadline. Selecting a result fills
  the field. OAuth resolves the submitted handle independently.
- **Browser accounts**: `appview::auth::accounts` keeps up to five sessions in
  one browser. Switching selects one account across tabs. Signing out of one
  leaves the others signed in. For multi-account writes, `X-Motet-Account`
  must match the active DID; a stale tab cannot select the writer by header.
  The hosted World directory, private scene reader and composer, signup
  codes, World management, applications, public listing changes, members-only
  cards and Lore, turns, Away, reading progress, protected drafts, player
  activity, Inbox and moderation require a browser session at the AppView,
  not a service token. So do GM appointments, campaign entries, character
  review, notebooks, public post edits, history, image requests, scene
  tools, roster sharing and World conversion.
- **Sign out everywhere** ends one account’s Motet sessions across browsers,
  including saved sessions. It does not sign out at the PDS. Migration
  `0017_remote_sign_out.sql` gives each login attempt a sequence number.
  The AppView records a cutoff per DID so an earlier login cannot finish
  after sign-out. It replaces each live grant with a sealed DID and advances
  its generation so a late refresh cannot restore it. If that account was
  active in another browser, keeping its other saved accounts requires a
  fresh sign-in as the same DID. This does not cancel posts in flight or
  transfer private retries to a new session.
- **Renewing permissions**: an older session may lack an RPC permission for
  membership, World discovery, management, applications, player activity,
  turns, Away, lore, character listings or members-only cards.
  Refreshing cannot add it. `auth::pds` checks the grant for the exact method and
  audience. A missing grant or PDS refusal to issue the token (403) yields
  `OAuthSessionRequired`, distinct from a World refusing the action.
  The player can request fresh consent for the same DID. Renewal replaces
  only the active grant, keeps other accounts and returns to a path,
  not a pending operation. A switch invalidates the old callback. This is
  not the separate approval needed to read or post in private Spaces.
- **AppView write grants and delegation**: ordinary OAuth sign-in requests
  `atproto`, repo access for Motet posts, profiles, characters and themes,
  `blob:image/jpeg` for public portraits and post images, and `rpc:` grants
  for specific tenor methods with `aud=*`. None grants private scene access.
  AppView methods that delegate to a member's PDS or a World's tenor
  (`beginWorld`, `finishWorld`, `openScene`, `setSceneCast`, `closeScene`,
  `getSceneControls`, `createPost`) call
  `auth::Server::delegated_session`: when invoked with `Caller::Service`, the
  AppView consumes the token's nonempty `jti` once in PostgreSQL and looks up
  an active unrevoked AppView OAuth `SessionRef` for that account. If the
  caller has no active AppView OAuth grant, it returns `403 Forbidden` with
  error `OAuthSessionRequired` (independent clients without an AppView OAuth
  grant can sign in to the AppView or call the tenor directly).
- **World settings and applications** ([ADR 0031](../adr/0031-world-settings-and-applications.md),
  [ADR 0032](../adr/0032-application-reviewers.md)):
  `appview::writes::world::management` requires both `actor` and
  `X-Motet-Account` to match the active browser account, even for reads.
  The PDS grant must cover `at.motet.pilot.play.manageWorld` or
  `at.motet.pilot.play.applications`, respectively, at the target World.
  Each procedure supports both reads and writes. The tenor consumes the
  token even on a successful read so it cannot be reused for a write.
  Members-only settings also require an eligible private roster session.
- **Saved themes** ([ADR 0035](../adr/0035-saved-themes.md)): a player's named
  themes are public records in their own repo. `writes::themes` saves them.
  A World copies the theme it uses.
- **Deleting a World** ([ADR 0034](../adr/0034-deleting-worlds.md)): the owner
  or a site operator (`MOTET_ADMIN_DIDS`) calls `deleteWorld`.
  `tenor::deletion` takes the World out of service in one operation and
  purges its rows in the background. The `#account` status hides it from
  public pages. Older log segments, archives and backups keep copies.
- **AppView write routing**: `MOTET_APPVIEW_TENOR_URL` and
  `MOTET_APPVIEW_TENOR_DID` select the default tenor for World creation, with
  the owner's sole PLC rotation key kept in the browser. Later World-scoped
  calls resolve the World's `#motet_tenor` endpoint through `motet-net`.
  The AppView queues each public post or edit in `service.outbox`. It saves
  the `publishing` stage before `createRecord` or `putRecord` and checks the
  PDS record after a lost reply. Each `play.submitAdmission` attempt uses a
  fresh service token. After six admission failures the job fails.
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
  transaction and consumes each mutation token's `jti` once. When a World
  action requires a GM audit, the writer records the actor in the same
  transaction. It does not copy private notes into the audit. Background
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

**Signup codes are not World invitations.** Operators in `MOTET_ADMIN_DIDS`
manage codes in Settings (`/settings#invites`, formerly `/admin`). The
AppView checks the active browser account on every request. Its proxy beside
the PDS can list, issue and revoke codes, not administer accounts. Both
validate the number of signups per code (1–100, default one). The PDS
tracks use. Revocation cancels the remaining uses, not existing accounts.

**Starting a World.** The browser generates the owner's PLC rotation key.
For public Worlds, the owner downloads the encrypted file and confirms saving
it before publication. A separate, revision-checked save publishes optional
table settings after creation. If that reply is lost, retry the settings,
not creation. The World can be visible while setup is incomplete: the owner
must re-import the file and verify the passphrase locally to finish setup.
For members-only Worlds, verification precedes World-specific approval and
creation. The private key and passphrase stay in the browser. The backup
protects the World's identity, not its data.

**World settings.** `tenor::management` checks the owner's DID and current
owner role. Its grants must cover the procedure and reads of the meta and GM
Spaces. Saving also requires permission to update the profile and create or
update `at.motet.pilot.worldConfig`. The shard writer checks the revision
against the World, audience, meta Space commit and configuration CID. It
saves the profile in the meta Space and the configuration in the public World
repo or private GM Space. Editing settings cannot switch audiences.
[Converted Worlds](#changing-a-public-world-to-members-only) keep a
separate private copy instead of changing either public record.

Owners can edit a theme for either audience. Only public Worlds can save
an announcement, locations and story arcs in World settings.
The announcement is one message on the overview, not an Inbox item. Each
list holds up to 48 entries, including archived ones. The owner can rename,
archive or restore an entry, but cannot drop its ID or move it between lists.
Public scenes refer to these IDs, not copies of the names. For a new scene,
`tenor::scenes` checks that each selected ID is active in the right list.
Archiving later preserves existing scenes and their opening receipts.

**Archiving a World.** Only the owner can archive or reopen a public or
members-only World. These operations require the current settings revision.
The tenor updates the signed configuration and a marker on the shard in one
transaction. A normal save cannot change the marker. Owners must shorten
legacy names over 64 characters first. A private profile with public scenes
prevents archiving: public clients cannot see the flag in the GM Space.

Archiving preserves the audience, membership, invitations, scene states and
turn deadlines. It blocks new admissions, scene and turn changes, settings
and lore edits, new character listings, members-only card changes, new
invitations and joins. Authors and owners can still remove character listings.
Members can still leave or be removed. They can clear
Away but not set it. Applications can be withdrawn or declined, not submitted,
revised or approved. Reopening restores the saved policy, not revoked access.

The AppView checks the public configuration on the World host before queuing
and sending a public post. It accepts a missing configuration for older Worlds.
For members-only posts it checks the archive flag with the reader credential.
A PDS write already in flight can finish. The tenor checks again at admission;
already admitted posts can still reach readers. If the PDS does not confirm a
send, an archive pauses further attempts to send it. Motet checks for the
original record. Until it appears or the World reopens, later public posts by
that player can wait behind it, including posts in another World.

**Public reads.** World pages, discovery and search share the query in
`appview::world_details`. It checks the public read cutoff and joins the
anonymously read profile to the configuration from Tap by World DID and
profile CID. If the records arrive out of order, the name can appear before
the matching theme, rules or application form. A profile alone cannot enable
open joining. A [beta about record](../adr/0028-atmosphere-groups-beta.md)
does not inherit legacy settings.

**Earlier themes.** `appview::theme_history` checks the owner’s current
public settings with the tenor. The revision must match the request and the
public projection must agree with the settings. The AppView checks up to 32
earlier configuration versions observed since the last deletion. It returns
distinct, valid themes for the same profile CID, excluding the current theme.
Version 11 added an index by revision and tracking for World settings
deletions, even if they arrive after a new record. Older projections rebuild
from the archive ([ADR 0007](../adr/0007-projections.md)). Restoring a theme
changes the draft, not the revision used to save it.

**Joining.** Invitations target a DID, even when the owner looks up a handle.
The tenor checks the invitation revision, signed permissions and caller on
acceptance or refusal. Ordinary members can leave; the owner can remove them.
There is no public roster. Members-only Worlds require an invitation. Public
Worlds may instead allow open joining or require approval.
`tenor::applications` checks capacity on the shard writer at join, submission
and approval. Ordinary members and outstanding invitations take seats;
pending applications do not. The deadline stops open joins, new applications
and unsolicited edits. Review, withdrawal and requested changes can continue
after it.

**Delegating duties** ([provisional ADR 0039](../adr/0039-january-tables.md)).
Only the owner can appoint ordinary members in `tenor::gm_roles`. Each
appointment names a membership revision. A membership write cancels it.
The AppView checks the browser account and method grant before sending and
before returning data. On each operation, including retries, the shard writer
checks the duty and the owner's current permissions. An appointment does
not grant a Space role, control of settings or invitations, or access to
applications.

- **Scenes:** open, recast and close scenes, manage turns, request rolls
  and schedule sessions. Opening a private scene needs separate consent.
- **Characters:** review the exact version of a listed public card or
  private sheet. New reviewers can see pending requests. Only the owner
  can require approval. It is off by default. Delegates cannot approve
  their own requests. Approval and retirement affect new assignments,
  not existing casts or earlier bylines.
- **Lore:** edit existing and new pages and manage campaign material.
  This includes access to earlier GM notes.
- **Moderation:** suspend or reinstate ordinary members without duties.
  Only the owner can also act on co-GMs. Suspension blocks new admissions,
  rolls and turns even after rejoining. It preserves reading access,
  duties and earlier posts. World moderation grants no access to site reports.

Archiving stops these changes. Owners can still revoke all duties for a
member and authors can withdraw character requests.

**Campaign entries.** Even for public Worlds, `tenor::campaign` encrypts
entries and receipts on the shard, outside repos and Spaces. Current
members can read shared entries, including journals and attendance plans.
Lore editors can remove but not rewrite another player's journal. Only the
owner and current Lore delegates can read GM notes. A separate index keeps
those notes and their count out of the shared list. A pinned campaign
announcement is for members, not the public announcement in World settings.
The owner or a Scenes delegate can manage it. A separate request returns
up to three of the most recently revised pinned announcements.

**Personal notes.** `appview::player_notes` encrypts one notebook per
account and World with the AppView session key. Saving requires an active,
unarchived World. The author can still read or delete it by World DID after
leaving. Deletion keeps a new revision without text so a stale save cannot
restore it. Migration 0022 stores these revisions in `service.player_notes`,
not the archive. Hosts process the text. Logs and backups can retain copies
of earlier data; removing access cannot recall them.

**Applications.** Every form requires a character name and posting pace.
The applicant and current owner can read active answers. The owner can
appoint ordinary members to help review applications in a public World.
For open joins, submissions and reviews, the owner's grants must allow
`play.membership`, `play.applications` and reads of the members Space.
Adding a player also requires permission to assign the ordinary role and
create the membership.

`tenor::applications` checks sharing separately from the terms. Omitting
`reviewRevision` on submission keeps review owner-only, as for older
applications. To share, the applicant must send the current revision of the
reviewer list. Only the owner gets the list itself. The tenor records the
approved appointments and checks each reviewer against them before returning
a page or accepting a decision. A membership write cancels that member's
appointment in the same transaction. A retry checks access again; it cannot
recover a withdrawn answer or grant a new reviewer access to an old submission.

Open joins, submissions and approvals must name the current terms. This
revision covers the World, join policy, pace, post length, rules, content
limits, recruiting title, notice, questions, character sheet template and
answer mappings. Changing the theme, announcement, locations or arcs does
not invalidate a submission. The owner or an authorized reviewer can request
changes, decline or accept. Approval requires the exact pending version and
matching terms. It grants membership without publishing a card or adding the
player to a cast.

**Character drafts** ([ADR 0036](../adr/0036-characters-and-casting.md)).
On each submission the applicant chooses whether to keep a draft if accepted.
This choice is separate from sharing answers with reviewers. With consent,
`tenor::applications::draft` copies the name, template and mapped answers
into the encrypted submission, never the posting pace. A request for changes
drops the draft. Withdrawal and refusal drop both answers and draft.
Acceptance drops the answers but keeps the agreed copy for the applicant
alone. The applicant can discard it by version. Changing roles does not clear
the draft if membership continues. Leaving or being removed does. None of
these actions removes earlier encrypted log entries.

**Posting.** In both kinds of World, posting requires membership, a place in
the cast and an open scene. The World must not be archived. Publishing to
the author's PDS does not guarantee admission. The cast lists players, not
characters. Unless speaking as a borrowed NPC, a player with assignments
must use one for each in-character post. A player without assignments can
narrate or, in public, use one of their own cards. Out-of-character posts
name only the player.

The AppView checks host support before sending assignments: `characterCast`
for public scenes, `memberCharacterCast` for members-only scenes. Older
hosts could silently ignore the fields. `tenor::admission` checks the speaker
on the exact author record against the scene on the shard writer. Neither a
new assignment nor a retry changes an earlier decision. Both readers let
players filter in-character and out-of-character posts.

**Scene tools.** `sceneTools` works in open public and members-only scenes
of unarchived Worlds. For private scenes the browser supplies a choice, not
a Space address. The AppView rechecks that choice, reader, account and grant
before sending and before releasing the reply. The tenor encrypts the
controls on the shard. A change names the scene CID, controls revision and
operation ID. An exact retry returns current controls, not the old choices.

- With character approval enabled, only the owner can lend one of their
  own approved characters to a cast member as an NPC. Each player can
  borrow one NPC per scene, and each card has at most one borrower there.
  The player can speak as that NPC instead of a regular character. The
  player remains the author. A new post requires the exact grant and
  approved public card CID or private sheet revision.
- The owner or a Scenes delegate can ask a cast member to roll or cancel
  the request. The player can decline or answer in a post. The tenor
  checks the request ID, player and dice at admission. Only the first
  successful placement consumes the request, in the same transaction as
  the roll. A request alone never rolls dice.

Neither feature grants posting rights or changes turn order. The original
admission attests the NPC grant or roll request used in a post. A later
edit cannot use the grant for another speaker or answer the request again.

For both posts and roll requests, the browser can combine like dice and
modifiers. It sends the count, sides and modifier, not the typed expression.
Applying the preview neither sends a request nor rolls the dice.

**Public play.** Anyone can read public scenes. Players with permission can
open scenes, change casts and close scenes. The overview and Play use the
published cast to identify the player's scenes, not to infer membership.
A public assignment names a card URI. The author DID must be in the cast.
A cast edit that omits `characters` keeps assignments for remaining players;
an empty list clears them. If a cast change rules out a speaker during an
unconfirmed public write, the outbox checks the original PDS record without
sending again or blocking later posts.

In a public, unarchived World, the owner can request the list of ordinary
members while choosing the cast. Permission to edit the cast alone does not
grant roster access.

**Moving a public scene** ([provisional ADR 0043](../adr/0043-scene-actions.md)).
`setSceneCast` can include `moveTo` for an open scene. The AppView checks
for `moveScene` before sending so an older tenor cannot apply just the cast
change. The tenor checks the current scene CID and each new location or arc
ID. Omitting either keeps it, even if archived. An empty string clears it.

Moving without changing players or assignments preserves turns, deadlines,
NPC loans and roll requests. The tenor advances the scene tools revision so
moving back to an earlier CID cannot restore stale controls. A cast or role
change cancels loans and requests instead.

The AppView checks the caller’s grant and the World’s public visibility
before sending a scene change and before returning the reply. A failed
final check can hide a committed change. An authorized exact retry returns
the original receipt without undoing a later move.

**Opening posts.** Opening a scene does not publish the opening post.
The browser keeps the optional prose in the tab until the scene opens and
it rechecks the author's account. The author then reviews and sends a normal
public post. If a reply is lost, retry only that operation with the same ID
and input. Once the post has a receipt, check admission against its URI and
CID. A refusal does not undo the scene or recall a published post.

**Suggested turns and Away.** Public Worlds use `play.sceneTurn` and
`play.away`. Members-only Worlds use `play.memberTurn` and `play.memberAway`.
The tenor spends a service token and checks membership even on reads. The
scene records cast order and `turnDays` (3, 7 or 14) for its own audience.
Omitting it means free posting, including for older scenes. Public cast edits
preserve the order of remaining players and append new players in DID order.
For members-only scenes, the new cast specifies the order.

`tenor::turns` keeps the current player and due time on the shard. It skips
ineligible and Away players when it checks the turn. No timer advances it.
The current player can pass. The owner or a Scenes delegate can assign an
eligible player without changing the order if the owner's grants allow
`setSceneCast`. In public scenes a GM with direct permission can also
assign. Both actions need the scene CID and turn revision. Private queues
are encrypted and separate from public activity.
Passing or assigning a private turn records the actor and World in the GM
audit, not the scene.

Turn order never restricts posting. The tenor advances the turn on the first
admission of an in-character post URI by the current player. Out-of-turn
posts, out-of-character posts, edits and retries do not advance it.

`tenor::away` encrypts each voluntary entry on the shard, outside repos,
Spaces and the GM audit. Only an explicit list request returns other members’
active entries, including optional notes and return times. A membership
write or the loss of the last active role clears that player’s entry. Restoring
the role never restores the note. Returning does not reclaim a skipped turn.

**Public characters.** Publishing a card writes to the player’s repo. Listing
it in a World is a separate `manageCharacter` operation. The tenor publishes
`at.motet.pilot.worldCharacter` with the author DID and record key, not a
copy of the sheet. Members can list their own cards. The author or World
owner can remove the exact listing, even after the author leaves. When
publishing from an application, the web app requests draft removal after
confirming the listing. Public bylines can link to the current card. Editing
or deleting it does not rewrite old posts.

`appview::writes::characters::portrait` uses `motet-media` to decode and
re-encode the cropped JPEG before upload to the author’s PDS. The AppView
checks the returned blob reference against the bytes. Serving requires the
exact, unlabelled public card version. It fetches the blob without the
reader’s credentials, checks its type, size and CID, re-encodes the pixels
and rechecks the card. This is not a general image proxy.

**Drafts and replies.** Players can save public drafts and reading places
per account in this browser. These unencrypted copies survive sign-out.
Settings can export or delete them independently of published records.
Neither feature stores private scenes. Replies pin the URI and CID of an
admitted post in that scene. A quote copies text into the new post; deleting
the original does not delete the quote.

**Public post changes** ([proposed ADR 0040](../adr/0040-post-changes.md)).
The AppView checks `exactPublicEdits` on the tenor before sending an edit,
mention or image. Only the author can edit the prose. `editPost` needs a
new operation ID, the existing post URI and CID and the current World
admission URI and CID. The outbox uses `putRecord` with `swapRecord`. A
lost reply calls for checking the exact record on the original PDS, not
creating a post or choosing a newer base. The record may already be public
even if the World refuses the edit.

The tenor checks the previous record against `replaces` and reads the new
record back from the author. The shard writer checks `previousAdmission`:
the same post CID can occur more than once. `Command::Edit` records that
check for replay. A successful edit keeps the place, speaker, reply,
mentions and attachments. It neither requests a new roll nor takes another
turn. Projection v14 keeps the original admission alongside the current
one. `observed_versions.first_rev` preserves repo order even if the same
bytes reappear. `scene_posts` checks the original pair for dice, roll
requests and NPCs. The original admission identifies the Inbox event.

`appview::post_history` walks back from a current public admission, one
version per request. A reply can lead only to the exact version it names
in that scene. Missing, ambiguous and hidden versions are unavailable;
the reader never substitutes today's text. The AppView rechecks the
account, safety settings and World read restriction before returning data.

A new public post can include up to four JPEGs with descriptions.
`appview::post_images` re-encodes them before upload. The outbox uploads
them to the author's PDS before publishing the blob references. To serve
an image the AppView checks the visible admission and post, verifies the
blob's type, size and CID, re-encodes it and checks visibility again.
An image can reach the PDS even if the post fails.

Authors can delete their own admitted public post at its exact version. Once
Tap delivers the deletion, Motet hides earlier versions without waiting for a
World closing. Recreating identical bytes at the same URI has the same CID.
Projection v14 tracks each deletion by URI and revision. Before showing a
new placement it requires a distinct earlier closed place for each observed
withdrawal. Neither deletion nor a World visibility change recalls copies.

**Public records in Settings.** `appview::writes::records` lists the active
browser account’s Motet posts, cards and profile directly from the PDS.
This includes posts no World admitted. The AppView checks each URI, record
type and CID. Deletion targets one reviewed version, refuses posts the
outbox may still publish and checks for absence at the PDS even after a
lost reply. The projection can lag behind the PDS.

**Members-only play** ([ADR 0037](../adr/0037-members-only-play.md)) is off
by default. In [invited mode](private-spaces-plan.md#private-play-for-invited-players),
private actions require active accounts on the configured invite-only PDS.
Players on other providers can still join public Worlds. On request, Home
and `/play/continue` ask the configured tenor for Worlds the player owns,
has joined or is invited to. A page with private Worlds requires an eligible
roster session. The list includes no rosters or scenes and grants no access.
Players can also enter a World DID at `/play/continue`.

**Members-only World.** For `memberOverview`, `memberLore`, `memberCharacters`,
`memberTurn` and `memberAway`, `actor` and `X-Motet-Account` must match the
active browser account. The AppView uses only the configured tenor. It
rechecks the session and method grant before returning data. On each call,
including retries, the tenor spends the service token and checks membership
and read access to the members Space. Turns also require scene access.

`tenor::member_overview` returns the current name, description, language,
genre, tags, system, pace, post length, rules, content limits and theme to
all current members, even when archived. `Details::member_overview` selects
these fields from the owner’s settings. The AppView rejects a reply for a
different account or World, or one containing recruiting or sheet settings.
The browser applies the theme after the check, not in server-rendered HTML.

`tenor::member_lore` encrypts the tree, pages and receipts on the shard,
outside repos and Spaces. The owner or a Lore delegate can edit if the
owner's grants allow `play.memberLore`. Save and delete require the current
revision. A retry cannot return superseded text. The GM audit records the
actor, action, World and time, not the page. Search covers only live pages.
The writer of each version decides whether members can read it after the
next edit. The tenor keeps up to eight such versions per live page, without
copying older saves. Restoring one makes a new edit. Deletion removes the
page's history from Lore, not from earlier log segments or backups.

**Members-only characters.** The shard encrypts cards, the name index and
receipts outside repos and Spaces. Listing returns names, IDs, authors and
revisions. Each sheet needs a separate request. New sheets must match the
World template. Edits keep the original fields. Edits and deletions require
the current revision. Former members’ cards stay hidden unless they return.
The tenor uses `motet-media` to re-encode private portraits. Only the
encrypted sheet contains the image, never the name index, scene, byline or
a public PDS blob. Omitting the portrait on an edit preserves it.

The owner or a Scenes delegate can open members-only scenes. Opening checks
selected card revisions and authors, then copies IDs, authors and names into
`memberRoles` in the private scene. An in-character post can name an assigned
ID in `memberCharacter`, never a public card URI. Only current assignments
count for posting as that character. The private scene's `memberHistory`
field preserves older bylines without retrieving a live sheet.

**Members-only scenes.** The audience is the World, not just the cast.
`memberSceneDirectory` lists choices one page at a time. It returns a short
code and, if supplied, a label shared with members. Never use the title as a
label. Motet requests separate consent for the roster, the selected scene
and posting. The AppView rechecks access before releasing prose. Private
posts and admissions go to Space repos, not the public firehose.

**Opening as a co-GM** ([provisional ADR 0041](../adr/0041-player-scene-consent.md)).
Neither a Scenes delegate nor the owner of a converted World needs a private
World creation receipt. They use the private consent callback and an explicit
prompt for `play.openMembersScene` at the selected World’s `<DID>%23motet_tenor`.
The only Space permission requested is read access to that World’s members
Space. The patched player PDS accepts this narrower audience under Motet's
`aud=*` declaration. It does not replace the request with the wildcard.
The AppView rechecks the duty or ownership, account and grant before sending
and before returning data. The tenor checks authority even on retries. Archiving
blocks new openings, not recovery of an authorized receipt. This approval
cannot create a World or replace consent to read a scene or post in it.

`memberSceneEdit` lets the owner or a Scenes delegate close, recast or
reopen the selected scene, not edit posts. A change requires the current
scene CID and Space generation. The shard writer changes the signed scene,
admission rules and turn queue together. Recasting a closed scene does not
reopen it. A cast change cannot grant reading access.

**Members-only activity.** `memberActivity` checks one World on request,
not the public Inbox. The tenor checks membership and access to each listed
scene. The AppView compares the greatest published place with the player's
saved mark, then rechecks the list. The World never receives the mark.
The browser gets a code, optional shared label, unread status and the
player's own turn deadline, not titles or posts. The browser passes a
choice once, in memory, to `/play/continue`. The AppView checks the scene
on the same activity page again before and after reserving the choice.
This neither replaces a pending request nor grants reading access. Keep
these results out of URLs, browser storage, public search and email.

**Resuming across devices.** `memberProgress` uses the same scene choice
and reader checks. After reading consent, **Continue from saved place**
requests the current mark before fetching any prose. It starts at the first
page only if the matching reply confirms there is no mark. Only an explicit
mark advances the furthest place read.

`memberDraft` requires a ready posting choice, even to load or delete. A
save keeps only the exact prose. Replacing or deleting requires the current
draft revision, not a post CID. Neither action publishes a post or resolves
an uncertain send.

The AppView encrypts each mark and draft separately for the player DID,
Space URI and generation. Migrations 0020 and 0021 keep them in PostgreSQL
service state, outside the archive, public Inbox and post attempts. See the
[request limits and restore boundaries](private-spaces-plan.md#returning-to-a-members-only-world).

## Changing a public World to members-only

[Proposed ADR 0038](../adr/0038-visibility-change.md) has a provisional,
**default-off** implementation for hosted Worlds. It requires members-only
play and a separate, shared `MOTET_WORLD_CONVERSION_KEY_FILE` on the AppView
and tenor. The key authenticates the AppView, not the owner. The World keeps
its DID. This change is permanent. Before confirmation, Manage warns:

> Anyone can still download records you and your players have already made
> public from ATProto endpoints, including those Motet operates. Copies
> cannot be recalled. Public posts already sent may still appear.

**Eligibility.** Only the current owner can confirm `convertWorld` against
the reviewed settings revision. The tenor checks the owner's authority even
on retries. It requires permission to manage both public and private settings.
The World must be active, public and unarchived. In invited mode the owner
and every member need active accounts on the configured PDS. Each ordinary
member must opt in through `rosterConsent`: current and future members will
see their DID. Members may withdraw before conversion starts. Any change to
their membership clears that choice, even an identical rejoin. The owner
cannot consent for them.

Resolve pending applications and invitations first. Players must finish or
discard any character drafts saved from applications. The tenor checks the
standard three Spaces, grants and roster, with at most 100 ordinary members
plus the owner. It accepts at most 2,048 public scene, admission and closing
records in total, including queued decisions. Custom Spaces or an incomplete
history can block conversion.

**Closing public play.** `appview::writes::world::conversion` records the
owner, operation and revision in `service.public_post_cutoff` before sending
the start request. This stops new public outbox sends, including edits.
Unsent jobs are cancelled. Uncertain writes can only be checked against
the original PDS, never sent again. The tenor waits for earlier authorized
requests before changing policy. `tenor::conversion` freezes public scene
changes and lets earlier admissions and closings publish to their
original destinations. The old scenes can still be public during this step.

**Stopping public reads.** The AppView compares the final World record
URIs and CIDs with the projection and checks the admitted author versions,
withdrawals and closings. It saves the final head, record pins and revisions,
restricts reads and advances `service.public_read_epoch` in one transaction.
The AppView discards ordinary XRPC responses that span that change. Even an
unrelated write may have committed; retry only the same operation and input.
Migration 0025 keeps the restriction outside the projection. Rebuilding
cannot reopen public pages, search, Inbox or exact scene and post lookups.

**Finishing.** The tenor checks the final head and roster again before
activating members-only play. It reissues current memberships without old
join dates or roster history. This resets co-GM duties, reviewer appointments,
Away status, character approvals and session RSVPs. Future members join by
invitation. New settings use an encrypted copy on the shard, not the old
public profile or configuration. New scenes use new private Spaces without
carrying over public drafts, casts or posting permissions.

Only `membersOnly` confirms that both hosts agree. If a reply is lost or
the result is `closing` or `checking`, the owner checks status and resumes
the same operation. The AppView never lifts the read restriction to recover.

**Earlier scenes.** The AppView's `memberHistory` procedure returns read-only
pages of up to 16 scenes or places, not raw records or images. It requires
confirmed conversion, matching history and a fresh `play.memberOverview`
check for membership and roster access before and after the query. It checks
the session, projection and safety settings again before releasing text.
Only visible admitted versions qualify. This does not grant access to new
private scenes.

## Finding and filtering public content

- **Search and discovery.** `appview::directory` and `appview::search` read
  public Worlds, scenes, admitted posts, lore, characters and people. A
  player’s list of Worlds with public posts is not a membership record.
  `writes::characters::directory` joins current, visible cards to World
  listings and admitted public play. Only the posts count as appearances.
  A cast assignment alone does not list a card. Profiles and direct card
  links use current public records, never historical or private copies.
  Edits target the player’s PDS; public views follow ingestion.
- **Public links and formatting.** `apps/web/src/lib/links` renders named
  links only to recognized Motet reader paths. It builds paths from DIDs,
  record keys and optional place or revision data, not arbitrary URLs.
  It renders text and elements, never author HTML. Public posts and Lore
  also support emphasis and inline code. The picker searches public Motet data,
  not Bluesky or private directories. It never uses selected prose as a
  search query. A link neither sends a notification nor grants access.
- **Lore.** The tenor checks editing permissions and parent and related page
  targets before publishing public `at.motet.pilot.page` records. The editor
  adds a related page when the prose links to another page in that World.
  Links inside spoilers and links to specific revisions do not count.
  Backlinks come from current pages, not an earlier version of the tree.
  `appview::lore` requires a live public page to read its history. It lists
  up to 50 observed versions. A direct revision link requires that exact URI
  and CID even outside the list. A missing version never falls back to the
  latest text. Restoring content writes a new revision. A suggested edit is
  a local copy to share, not a submitted change.
- **Player activity.** Home and Inbox ask `at.motet.pilot.listActivity` for
  the player’s turns, outstanding invitations and their own application
  status in public Worlds. This is separate from the hosted World directory
  and does not require members-only play. The AppView derives the player
  from the browser session and requires the same DID in `X-Motet-Account`.
  It requests a single-use `play.listActivity` token for the configured
  tenor’s DID, not a World. Both responses use `private, no-store`.

  On the shard writer, `tenor::activity` consumes the token and checks up to
  four Worlds and four ordered scene queues **in total** per page. It skips
  archived and members-only Worlds, even those with public profiles. It
  checks membership and Away status and can advance past ineligible players.
  Only the applicant gets an application status here. No Away notes, answers
  or reviewer feedback appear. A cursor sealed for that player resumes after
  a World or within its turns. Each page checks current state again.

  `appview::writes::world::activity` rejects a mismatched player, unexpected
  fields or conflicting entries. It requires a visible public profile and,
  for a turn, the exact open scene version, title and cast entry. A cutoff
  in progress, an inactive World, a mute or a block can hide items. Muted
  words apply to World names and scene titles. Filtering can leave an empty
  page with a cursor. The AppView rechecks the selected account and RPC
  grant before returning each page.

  The browser waits for safety settings and applies them again. If a page
  has no visible matches, it follows the cursor automatically, up to three
  pages per load. **More activity** continues from there. A safety change
  resets paging. A hidden tab clears activity and waits for account
  verification before reloading. Activity and Inbox post links disable
  hover preloads so pointing at a link does not request the destination’s
  account data.

- **Inbox.** `appview::inbox` derives recent public posts and direct replies
  from current admissions. Word mutes compare scene titles, full posts and
  image descriptions after Unicode normalization (NFC) and lowercasing.
  Following is independent of notification level and grants no read access.
  A scene override takes precedence over a World override, then the
  player or watching default.
  PostgreSQL service tables retain these choices and per-account read marks
  across projection rebuilds. Settings shows the count of unavailable watches
  and overrides, not their names. Readers can clear them all. The AppView
  rechecks the count before clearing them and leaves visible choices alone.
  Player activity is separate from watches, notification levels, quiet hours
  and read marks. The badge counts unread public replies and, by separate
  opt-in, mentions. There is no push delivery.

  A public post can explicitly mention up to eight other cast members.
  Migration 0023 adds `service.inbox_preferences.mentions`, off by default.
  A mention highlights only a post already in the reader's feed. It cannot
  override a mute or a replies-only choice. A reply takes precedence. Edits
  keep the original admission's event ID and cannot add recipients. This
  preference does not enable email. Migration 0024 uses the v12 projection
  to reconcile read marks on edited places before the rebuild to v14.

- **Daily email** ([ADR 0033](../adr/0033-inbox-reminders.md)). The AppView
  accepts same-origin browser requests at `POST /oauth/inbox-email` for
  the selected account. Migration `0018_inbox_email.sql` stores enrollment
  and request limits separately from Inbox preferences. The AppView seals
  the address and pending code with the account DID using the session key.
  The DID also identifies the row in plain text. Status can return a masked
  hint, not the address or code. Five wrong guesses or 15 minutes invalidate
  the code. Verification seals the contact again without the code and
  changes the revision required for removal.

  Projection version 12 adds `observed_versions.first_seq`. Rebuilding
  from the archive restores the first batch number for each URI and CID,
  not consent. Verification records the current projection position, or `-1`
  for an initialized empty archive so batch zero counts. `inbox::daily_window`
  uses the same 500 recent events as Inbox. Only an unread public post whose
  original admission first appeared after the saved position can trigger a
  reminder.

  The worker in `auth::inbox_email` rechecks the enrollment, projection
  position, account status, notification choices, safety settings, read
  mark, public read cutoff and local quiet hours before committing a send.
  Quiet hours defer the check without advancing the position. A check that
  finds only muted posts or a known inactive reader advances it silently.
  The worker commits before SMTP. If the reply is lost, it does not retry.

  Without `MOTET_APPVIEW_INBOX_EMAIL_CONFIG`, delivery pauses and players
  can still check status or remove the setting. Rebuilds do not send mail.
  After restoring service state, keep delivery off until you can rule out
  stale consent and repeated sends. If in doubt, require fresh verification.

- **Reports.** The web app asks the reporter to confirm delivery to Motet,
  including for reports against a World owner. `appview::moderation` stores
  reports in service tables, never on a World’s tenor. A post report pins
  the admitted public post’s URI and CID, not a copy of the prose. From a
  private scene, the reader can report only the author’s account. The report
  names both accounts and includes a reason and optional note, not a post,
  scene or World reference. The browser checks the reader’s filters before
  sending and before showing a receipt.

  Reviewers come from `MOTET_APPVIEW_MODERATOR_DIDS`, not World roles or
  signup permissions. Neither the reporter nor the subject may review the case.
  Without an eligible reviewer the AppView refuses a new report. Reader
  filters are separate account choices, not World sanctions.

## Still to come

- **Private Spaces in the AppView** (proposed [ADR 0022](../adr/0022-private-space-ingestion.md)):
  general ingestion, missed notification recovery and payload-key erasure
  are not complete. The [conversion path](#changing-a-public-world-to-members-only)
  does not supply general ingestion or erase public records.
- **Members-only post changes**: the public editor, version history and
  image uploads do not extend to private posts. A public blob grant cannot
  authorize a private upload. See [ADR 0040](../adr/0040-post-changes.md).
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
