# Invite-only player ingress

This overlay replaces the [router](../../router/) deployment. It does not
change the shared [edge](../) or start the [player PDS](../../player-pds/).
The ordinary router has no player route. Apply this overlay **instead of**
the ordinary router when player accounts should be reachable. Both use
`Recreate`: expect a short interruption to all public listeners, including
NetBird, when switching.

## Prerequisites

- Use the explicit OVH kubeconfig from the [node runbook](../../README.md).
  Point `pds.motet.at` and `*.player.motet.at` at the node, without another
  proxy in front. Public ports 80 and 443 must reach HAProxy for ACME.
- Reserve ClusterIP `10.96.0.17` for `motet-tap-https` in `motet-release`.
  Check that no other Service has it. Only this internal listener routes Tap's
  wildcard handle lookups. It has no host port or NetBird fallback. Keep its
  address in sync with the [Tap firewall](../../tap-egress/).
- The private Service `motet-player-pds.motet.svc.cluster.local:4800` must
  already serve the intended **invite-only** PDS. Check its issuer,
  `.player.motet.at` handle domain, mail settings and `PDS_INVITE_REQUIRED`.
  Set `PDS_TRUSTED_PROXY_HOPS=1`. Do not expose the Service directly.
- For first installation only, create the certificate directory before the
  router restarts. Preserve `/var/motet/data/player-caddy` (mode `0700`,
  owner `65534:65534`) on subsequent deployments. From this directory:

  ```sh
  kubectl apply -f prepare-volume.yaml
  kubectl -n motet-release wait --for=condition=complete --timeout=90s \
    job/motet-player-caddy-directory
  ```

## Activate and verify

```sh
kubectl apply -k .
kubectl -n motet-release rollout status deployment/motet-router
kubectl -n motet-release get endpointslices -l kubernetes.io/service-name=motet-tap-https
```

Wait for a ready endpoint on port 9444 before updating Tap.

Only the router pod can reach the player Caddy listeners. HAProxy sends
player TLS with a PROXY v2 header over loopback. Caddy requires matching
SNI and Host, discards client forwarding headers and supplies one client
IP to the PDS. The PDS Service itself trusts that hop, so keep other cluster
workloads trusted; Flannel does not enforce Kubernetes NetworkPolicy.
Do not add another service or host port for the loopback listeners.

From outside the cluster, verify:

- The existing Motet, tenor, assigned World and NetBird TLS endpoints still
  work. Verify the public client IP reaches the PDS rate limiter; a pod
  readiness probe cannot establish how the host port forwards addresses.
- HTTP redirects to HTTPS. Check `/account/signup`,
  `/.well-known/oauth-authorization-server` and
  `/xrpc/com.atproto.server.describeServer` at `pds.motet.at` over trusted
  HTTPS. Check `inviteCodeRequired` before sending invitations.
- `/admin`, `/_tls-check`, `/xrpc/com.atproto.admin.getInviteCodes` and
  `/xrpc/com.atproto.server.createInviteCode` return 404 on the public
  origin. Issue invitations in **Account → Manage invites** as a verified
  operator. AppView contacts only the private invitation endpoint.
- For a newly assigned handle, `/.well-known/atproto-did` returns the right
  DID. No account or OAuth pages are served on handle origins. The PDS's
  internal `/_tls-check` must refuse unassigned handles before Caddy issues
  a certificate. An existing certificate can outlive an assignment; the
  PDS checks the current assignment on every lookup.

To remove public player ingress, run `kubectl apply -k ../../router` and
check rollout status. Leave the certificate directory, PDS data and keys
intact. Verify the existing shared listeners again. This does not change
the web signup provider or stop the PDS.
