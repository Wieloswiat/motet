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

Upgrade the invitation sidecar before enabling shared signup codes. It must
honor the requested number of signups. Stop the web adapter and AppView and
take a local PostgreSQL snapshot before migrating. Roll out the new tenor,
then AppView and finally the web adapter.
A tenor with protected Worlds refuses ordinary startup without invited play.
Do not substitute the loopback test switches. AppView runs SQLx migrations
through 0016 and rebuilds projection v10 from the archive when needed.
Once those migrations have run, older binaries can reject the database.
If startup fails, keep writes stopped and fix forward with a compatible
build. Do not delete migration entries, drop service state or restore only
one of the archives. Do not mix AppView versions with different browser
session formats. Restart interrupted logins after the upgrade. Do not roll
back tenor with pending admissions that have rolls: older publishers do not
include the results.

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

For an application rollback reapply the previous known-good **digest set**
after checking database migration compatibility. A pod rollback does not undo
a PostgreSQL migration. To take only Motet offline, scale down its edge and
application deployments, including `motet-player-pds`. The player proxy
runs inside the shared router. Leave the router running for NetBird. Never
delete the namespace, Secrets, claims or state directories as part of a rollout.
