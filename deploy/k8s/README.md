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
