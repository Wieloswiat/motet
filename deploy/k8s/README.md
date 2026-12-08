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
   web and Tap after its gates pass. For a local Nix release the node has a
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
   for svc in appview tenor tap web; do
     nix build --no-update-lock-file ".#$svc-image" -o "result-$svc"
     "./result-$svc" | docker load
     docker tag "motet-$svc:dev" "127.0.0.1:15555/motet-$svc:$rev"
     docker push "127.0.0.1:15555/motet-$svc:$rev"
   done
   ```

   Use each pushed **digest** with `localhost:5000/motet-<service>` on the
   node. The uploader's `127.0.0.1:15555` is not a node image reference.
   Update the four image digests in `ovh/kustomization.yaml` and run
   `kubectl apply -k ovh`. This includes the [Tap egress overlay](tap-egress/README.md); never use the bare
   app base with automatic discovery enabled. Keep the fixed internal DNS,
   database and edge IPs aligned with its packet filter.

3. The [edge](edge/) serves the shared web/OAuth origin, the tenor and the
   World handle lookup. Preserve `Host` and WebSocket upgrades. Publish A (or
   equivalent CNAME) records for `motet.at`, `tenor.motet.at` and
   `*.worlds.motet.at`. Caddy obtains individual World certificates only for
   handles already assigned by the tenor. Never point a wildcard at an
   unrestricted on-demand certificate listener. The edge Service stays private. Apply `kubectl apply -k edge` and
   `kubectl apply -k router` from this directory. The router owns the public
   IPv4 TCP ports 80/443; only Motet SNI names go to Caddy. Other TLS, including
   NetBird certificate challenges, passes through unchanged to
   `netbird-reverse-proxy.netbird-proxy.svc.cluster.local:443`.

## Player accounts

The [player account host](player-pds/README.md) is staged separately. Do not
expose it or switch signup as part of an ordinary web deployment.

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
after checking database migration compatibility; a pod rollback does not undo
a PostgreSQL migration. To take only Motet offline, scale down its edge and application deployments;
leave the shared router running for NetBird. Never delete the namespace, Secrets,
claims or state directories as part of a rollout.
