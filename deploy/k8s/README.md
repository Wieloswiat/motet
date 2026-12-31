# Motet on the OVH node

The deployment target is the single Talos node `kourai-ovh` (`51.77.216.114`),
not the local `admin@kourai` lab. There is no default storage class or shared
Ingress controller. This setup uses PostgreSQL, SeaweedFS and Tap on the node;
PLC, user PDSes and the relay are the public atproto network. The state disk is
a single failure domain. See [state and backup](state/README.md) before taking
real player data.

## Bootstrap and release

1. Select the OVH kubeconfig explicitly and check the node IP:

   ```sh
   export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
   kubectl get nodes -o wide
   kubectl apply -f release/registry.yaml
   kubectl create namespace motet
   kubectl apply -f tap-egress/namespace.yaml
   ```

   These paths are relative to `deploy/k8s`. For an existing installation,
   keep the namespaces, Secrets and volumes. Follow the [state bootstrap](state/README.md).
   Do not regenerate keys to recover an existing installation.

2. Use images built from the intended revision. CI publishes AppView, tenor,
   web and Tap after its gates pass. Include the player PDS when deploying
   the player portal. For a local Nix release the node has a
   registry bound to **127.0.0.1 only**; it has no public Service. Allow plain
   HTTP for _only_ this loopback registry in containerd:

   ```sh
   talosctl --context kourai-ovh -n 51.77.216.114 -e 51.77.216.114 \
     patch mc --mode no-reboot --patch @release/loopback-mirror.yaml
   kubectl -n motet-release port-forward deployment/registry 15555:5000
   ```

   With the port-forward open, from the repository root:

   ```sh
   set -euo pipefail
   test -z "$(git status --porcelain)"
   rev=$(git rev-parse HEAD)
   for svc in appview tenor tap web pds-rs; do
     nix build --no-update-lock-file ".#$svc-image" -o "result-$svc"
     "./result-$svc" | docker load
     docker tag "motet-$svc:dev" "127.0.0.1:15555/motet-$svc:$rev"
     docker push "127.0.0.1:15555/motet-$svc:$rev"
   done
   ```

   Use each pushed **digest** with `localhost:5000/motet-<service>` on the
   node. The uploader's `127.0.0.1:15555` is not a node image reference.
   Update the four image digests in `ovh/kustomization.yaml`. Pin the same
   AppView digest for the invitation gateway in `player-invited`, and the PDS
   digest in `player-pds`. Check all three rendered overlays. Apply `ovh`
   **only after the player and protected store steps below**. It includes the
   [Tap egress overlay](tap-egress/README.md); never enable discovery on the
   bare app base. Keep the fixed internal DNS,
   database and edge IPs aligned with its packet filter.

3. The [edge](edge/) serves the shared web/OAuth origin, the tenor and the
   World handle lookup. Preserve `Host` and WebSocket upgrades. Publish A (or
   equivalent CNAME) records for `motet.at`, `tenor.motet.at` and
   `*.worlds.motet.at`. Caddy obtains individual World certificates only for
   handles already assigned by the tenor. Never point a wildcard at an
   unrestricted on-demand certificate listener. The edge Service stays private.
   Apply `kubectl apply -k edge` and
   `kubectl apply -k edge/players` from this directory. The base `router`
   overlay alone disconnects player accounts. The router owns the public
   IPv4 TCP ports 80/443; only Motet SNI names go to Caddy. Other TLS, including
   NetBird certificate challenges, passes through unchanged to
   `netbird-reverse-proxy.netbird-proxy.svc.cluster.local:443`.

## Player accounts

The OVH overlay now selects **invited players** on `https://pds.motet.at`.
First configure the [account host](player-invited/README.md) and
[player edge](edge/players/README.md). Check TLS, invitation enforcement,
email confirmation, handle resolution and the authorization server. The
[staging overlay](player-pds/README.md) alone stops the PDS.

Follow the [protected store runbook](protected-store/README.md) before the
first application rollout. Never repeat the bootstrap on an existing store.
Stop any check pod before starting AppView. Keep the same protected keys and
volume on every restart and rebuild. The protected claim, like the other
claims, lives on this one node. No off-node backups are enabled.

Update the player edge before Tap. The internal `motet-tap-https` Service
must have a ready endpoint on port 9444. Plan for a short interruption to
shared public listeners during the router restart. Provision the independent
invitation password once, then roll out `player-invited`. Confirm the private
invitation endpoint rejects an unauthenticated request.

## January playtest candidate

This is a provisional upgrade plan from **projection v12 and SQLx 0021** to
**v14 and 0025**, not a deployment record. No production change is included.
Keep the [invited play](#upgrade-invited-play) prerequisites, owner notice
and checks below. For January use this sequence, not the earlier v12
rollout sequence. Do not mix revisions. Leave World conversion off.
Only public posts support corrections and attachments. `memberSceneEdit`
changes a private scene, not its posts.

1. **Rehearse recovery first.** Follow the
   [private play gates](../../docs/architecture/private-spaces-plan.md#release-gates),
   including a disclosed backup lifetime and a test of owner export and restore.
   During approved downtime, drain requests and stop all writers. Record
   image digests and `projection.meta.archive_seq`. Encrypt a consistent
   backup, store it off-node and test it in isolation. The
   [state backup](state/README.md) covers PostgreSQL, the ordinary archive
   and tenor storage, **not** the
   [player PDS](player-pds/README.md) or the
   [protected store](protected-store/README.md).
   Capture those volumes and their Secrets separately. Preserve the AppView
   signing and session keys, tenor master key, PDS keys and both protected
   archive keys. Do not regenerate them. Keep `motet-invitations` and
   `motet-player-pds-mail` separately. Hold the release until the restore
   test includes reading a private post. A rebuild does not check bodies.
   Verify the original account, repo, blob, signing identity, marks and
   drafts. Keep the restored copy isolated from production, peers and mail.
2. Restart PostgreSQL and SeaweedFS first. Keep player traffic off. Update
   the invited PDS and invitation sidecar together, then tenor. Require the
   candidate lexicons and the [scene consent patch](../../docs/adr/0041-player-scene-consent.md)
   in the PDS image. Run the patch’s consent tests separately; the image
   build skips them. Verify invite-only signup, email verification and
   password recovery. Keep account migrations off.
3. **Keep the old projection in place.** With Inbox read marks present,
   `0024_original_inbox_marks.sql` requires v12, including its views. Stop
   if it is missing or from another version. Recover matching v12 data
   before migrating. Do not clear the marks or change the version number.
   Allow space for both projections and time for migration and replay.
   With ingestion stopped, run one candidate AppView `rebuild` against
   the original archives with the protected sidecar running. Use a one-shot
   Pod without the AppView HTTP probes or automatic restarts. `rebuild` and
   `serve` both migrate first. `migrate` alone does not rebuild, and the
   `serve` startup probe allows only about ten minutes.
4. Check `_sqlx_migrations` through `0025_world_conversion.sql`. Stop on
   a checksum mismatch. Verify these changes before starting `serve`:
   - 0022 adds `service.player_notes`. 0023 adds
     `service.inbox_preferences.mentions`, off by default.
   - 0024 reconciles read marks on edited posts with the original admission.
     Check two edited posts: one read and one marked unread on v12.
   - 0025 extends `service.public_post_cutoff` and initializes the single
     row in `service.public_read_epoch`. Require it even with conversion off.
     Archive replay cannot recreate these choices or restrictions.
   - Check `projection.meta` for version 14 and an archive sequence at least
     as high as before. Verify `projection.observed_versions.first_rev`,
     `original_admission_uri` and `original_admission_cid` in
     `projection.admitted_posts`, and the `projection.scene_posts` view.
     Stop the rebuild Pod before mounting its volume again.
5. After a restore, [disable reminders](#inbox-reminders-on-ovh) and
   reconcile pending writes **before** `serve` starts background workers.
   Restart Tap, start only the new AppView and confirm acknowledgements.
   In `/oauth/client-metadata.json`, also require
   `rpc:at.motet.pilot.play.<method>?aud=*` for `gmRoles`, `characterReview`,
   `worldModeration`, `campaign`, `memberActivity`, `memberSceneEdit`,
   `sceneTools`, `rosterConsent`, `convertWorld` and `openMembersScene`.
   The metadata is not the player's grant. Start web last. Renew older
   grants for the same account. Update Inbox clients for `mention` items
   and the `needsUnread` filter.
6. In isolation, test **invited mode**, not just the loopback switches.
   Require denial of private access after an account moves or becomes
   inactive. Check that players on other hosts can still play publicly.
   For a co-GM with the Scenes duty, require explicit
   `openMembersScene` consent for one World’s `<DID>%23motet_tenor` and
   a read of only its roster. Never widen that request to `aud=*`.
   Check rejection for another World and after revocation, including an
   exact retry. This approval must not grant ownership, scene reading or
   posting.
7. As a member, check the tenor’s `play.getSceneControls` directly.
   Require `sceneTools: true` in both audiences. The AppView omits it.
   Revoke a borrowed NPC, decline a roll request and confirm a retried
   answer rolls only once. Simulate a lost private send reply: the OVH overlay
   sets a 50-second HTTP timeout, below the 60-second send limit. Check status
   in the same session and retry only the same attempt. Its claim can last
   90 seconds. Require `published: true` before confirming publication.
8. Require `exactPublicEdits: true` on the tenor before testing public edits,
   mentions or images. New edits need `replaces`, `previousAdmission` and
   `previousPost` in `play.submitAdmission`. Never retry as a create or
   with only the previous post CID.
   Restart the isolated tenor after a public edit. Verify one place, the
   original roll, the exact version a reply answered and no second Inbox
   alert. Recast a private scene and check older bylines. Restore a notebook
   and check that another account cannot read it. Confirm former members
   cannot fetch private portraits, announcements or members-only activity.

**Fix forward.** Even a refused edit can leave `Command::Edit` in the shard
log and World snapshot. An older tenor cannot replay it. A checkpoint does
not make rollback safe. Older hosts also lack the new casting and approval
checks. Older AppView workers cannot process replacement records or pending
image uploads. On failure keep writes stopped. Preserve the outbox, original
operation IDs, both archives and service state. Never restore only one
store or erase migration history to restart an older binary.

### World conversion is separate and off by default

Do not enable [conversion](../../docs/architecture/overview.md#changing-a-public-world-to-members-only)
as part of this upgrade. Leave `MOTET_WORLD_CONVERSION_KEY_FILE` unset
on AppView and tenor. Leave `MOTET_WEB_WORLD_CONVERSION` unset on web.
It only controls what the page shows. Removing a key cannot undo a conversion.
Never run old or disconnected AppView workers against
this data: every reader and sender must honor the same service database.

For a **disposable local rehearsal only**, use the isolated members-play
stack. Both servers need the same dedicated key in a private regular file
(32 raw bytes, mode 0600). Set `MOTET_WORLD_CONVERSION_KEY_FILE` to its
absolute path. Never reuse archive, session or signing keys. Keep the key
and `X-Motet-Conversion` header out of logs. Run `tests-members-play` with
`MOTET_TEST_WORLD_CONVERSION=true` to include `visibility.e2e.ts`. This test
switch does not configure either service. Never run it against OVH.

- Check refusal for a non-owner, a missing or revoked roster opt-in and an
  archived World. Before confirmation, require the warning that anyone can
  still download earlier public records, including from Motet hosts.
- Lose a reply while earlier public decisions drain. Check status and
  continue the **same operation** as the same owner. `closing` and `checking`
  are not success. A pending start can block public sends even before the
  tenor accepts it. Check account eligibility, tenor publication, Tap delivery
  and matching history if progress stops. Do not resend uncertain posts,
  disable the cutoff or edit the receipt. Only `membersOnly` confirms completion.
- After restart and rebuild, check that only current members can read the
  old scenes through Motet. Check search, Inbox, images and exact versions
  as a nonmember. Verify that raw public records remain downloadable and
  new private posts stay out of public repos. Never serve a restored copy
  until every restriction agrees with the tenor, including pending changes.

## Upgrade invited play

Render `ovh` and `player-invited` first. Use the same AppView digest for
AppView and the invitation sidecar. Keep `MOTET_INVITED_PLAYER_PDS` set to
`https://pds.motet.at` on AppView and tenor. Do not substitute the loopback
test switches or apply every workload at once.

Before upgrading, tell owners of existing members-only Worlds what will
change. Earlier releases described settings as visible in the GM Space.
After this upgrade, current members can see the name, description, genre,
language, tags, system, pace, post length, rules, content limits and theme.
This applies to archived Worlds too, without another save. Allow owners to
review or remove sensitive text on the old release first. If necessary,
reopen a World to edit it, then archive it again. Hold the upgrade until
any concerns are resolved. Recruiting answers, GM notes and sheet mappings
remain private.

1. Check pending logins, refreshes and queued writes. Stop the web adapter,
   then AppView. Wait for the old Pod and its database connections to exit.
   Keep the protected store mounted by at most one AppView. Take a private
   PostgreSQL dump and check it with `pg_restore`. A readable local dump is
   not a recovery test or an off-node backup.
2. Update the player PDS and sidecar together; the PDS image includes the
   lexicons. Check that the private invitation endpoint still refuses
   anonymous requests.
3. Roll out tenor with one writer per endpoint. Old hosts can silently drop
   turn order or character assignments. As a member, call the tenor’s
   `at.motet.pilot.play.getSceneControls` for the World. Check `characterCast`
   and `orderedTurns` for public scenes. For private scenes require
   `memberCharacterCast` and `memberOrderedTurns`. The AppView omits both
   private flags. These flags do not grant permission.
4. Start only the new AppView. Check SQLx migrations through 0021,
   `service.oauth_sign_outs` and the contact and limit tables. Migration 0019
   raises the limit in `service.members_scene_open_attempts` to 14,336 bytes
   for a sealed attempt with a private cast. Check `service.members_scene_progress`
   and `service.members_scene_drafts` from 0020 and 0021. The archive cannot
   recreate either table. Preserve the AppView session key and tenor master
   key. Restoring an old dump can bring back deleted drafts.
5. Verify projection v12. Migrations 0019–0021 do not require rebuilding it.
   For older projections, allow room for both copies and wait for the rebuild
   to finish. The archive sequence must reach at least the previous value.
   Check `projection.observed_versions.first_seq` and the revision index.
6. In `/oauth/client-metadata.json`, check for `rpc:at.motet.pilot.play.<method>?aud=*`
   for each of `manageCharacter`, `memberCharacters`, `memberOverview`,
   `memberLore`, `memberTurn` and `memberAway`. Start the web adapter last.
   Restart interrupted logins. Update pilot clients with the release.

With consenting players on the invited PDS, check an existing private World
as both owner and ordinary member:

- Check `getMemberSceneContinuation` for `postingAvailable`, `tableAvailable`,
  `progressAvailable` and `draftAvailable`. These report AppView support,
  not tenor support or the player’s permissions.
- On `OAuthSessionRequired`, choose **Update permissions** for that account.
  Token refresh and Space approval cannot add missing methods. Renewal keeps
  pending attempts but requires fresh Space approval. Reselect the World if
  an earlier roster approval cannot resume.
- Check roster access separately from OAuth. Editing Lore needs the owner’s
  `play.memberLore` grant. Assigning a private turn needs the owner’s
  `play.setSceneCast` grant. Renewal cannot change World roles or grants.
- Read an older scene without turns. In a new ordered scene, check that the
  current player’s in-character post advances the turn once. Reopen a saved
  draft and reading place on another device after approving access there.

A listed card can have zero posts, so `listWorldCharacters` can omit `firstAt`
and `lastAt`. Clients publishing an approved draft must reserve its card key
before writing to the player’s repo. A reservation is not a publication receipt.

After migration, fix forward with compatible binaries. Do not mix AppView
workers: older workers cannot handle `read_back` jobs. These check whether
an uncertain post reached the player's PDS without sending it again. Once
the new tenor writes character decisions, earlier versions may fail to
replay the shard. A checkpoint does not remove a `RefuseCharacter` decision
from a World snapshot. Older hosts may also reject saved sheets or drafts.
An older AppView does not honor sign-out across browsers. Older versions can
reject World settings or hide them after an owner saves places, an announcement
or an advanced theme. Older tenors cannot read newly sealed private scene
opening receipts, even for scenes without turns. They can allow writes to
archived Worlds or lose turn changes. Do not roll back tenor
with pending admissions that have rolls: older publishers omit the results.
Never delete migration entries, drop service state or restore just one
archive. If startup fails, keep writes stopped.

## Inbox reminders on OVH

The `ovh/inbox-email.yaml` patch enables optional reminders. It reuses only
`PDS_EMAIL_SMTP_URL` and `PDS_EMAIL_FROM_ADDRESS` from the account host’s
`motet-player-pds-mail` Secret. It does not read player mailboxes. The init
container copies the two fields to `smtp-url` and `sender` under
`/run/motet-mail` on a memory volume. AppView runs as 65534 and requires
private regular files (0600, at most 8 KiB each, no trailing newline).
Restart the Pod after rotating these credentials.

Before enabling delivery, run the candidate AppView image with that init
container, mount, `MOTET_APPVIEW_INBOX_EMAIL_CONFIG=/run/motet-mail` and
`MOTET_APPVIEW_PUBLIC_ORIGIN=https://motet.at`, and `check-inbox-email`
instead of `serve`. It checks TLS and authentication with an SMTP NOOP.
It does not send mail, read the database or test arrival in a mailbox.
Use SMTPS or port 587 with required STARTTLS. Do not copy secret values
into logs, shell arguments or repository files.

To pause, omit the patch from the overlay and restart AppView without the
config path. Existing contacts can still be removed. After a restore, keep
delivery off until you reconcile later removals and delivery attempts.
When either is uncertain, clear affected contacts and require fresh consent.
See [ADR 0033](../../docs/adr/0033-inbox-reminders.md).

## Verify and roll back

Check the four application deployments, both state deployments and their
endpoints. A green Pod is not a federation or login test. From outside the
cluster verify the homepage, an anonymous `getSession` refusal, OAuth client
metadata, the tenor DID document and the World handle lookup for a known
World. Check that the public relay is connected and Tap's archive deliveries
are being acknowledged. Complete OAuth, World creation and a post with a
consenting account before announcing those user journeys as tested.

NetBird must remain a ClusterIP backend without its own `hostPort` while the
router is running. Its certificate store is retained separately on the node
at `/var/netbird-proxy/certs`. To revert to the old public listener, first
scale the router to zero and wait for its pod to stop. Restore NetBird’s
`hostIP: 51.77.216.114` and `hostPort: 443` on its TCP 443 port, keeping the
certificate volume. Verify the TLS certificate on a known NetBird service.
This rollback disconnects Motet, not the underlying NetBird node.

Only reapply the previous known-good **digest set** if it supports the
database migrations and the current shard state. A Pod rollback does not
undo a PostgreSQL migration.

To take only Motet offline, scale down its edge and
application deployments, including `motet-player-pds`. The player proxy
runs inside the shared router. Leave the router running for NetBird. Never
delete the namespace, Secrets, claims or state directories as part of a rollout.
