# Tap egress on Talos

On OVH, deploy with the [OVH overlay](../README.md), which includes this
firewall. The app base keeps Tap at zero replicas. This overlay enables Tap and adds the firewall in
the same Deployment update. Create `namespace.yaml` before creating Tap's
secrets. Do not separately apply or scale up the app base.

The firewall runs in the Tap pod's network namespace before the Tap process
starts. The init container has only `NET_ADMIN`; Tap runs as a non-root user
with no capabilities or service-account token. Talos's baseline Pod Security
policy disallows `NET_ADMIN`; the exception applies only to namespace
`motet-tap`. Do not run unrelated pods or delegate pod creation there. The init
container runs `nft` from the pinned Netshoot image. If it cannot install the
rules, Tap does not start. Do not use `hostNetwork` in this pod.

The firewall checks the packet destination after DNS resolution, including new
connections after a redirect. It accepts TCP port 443 to public IPv4 addresses,
with these exceptions needed for Tap to run:

- DNS (UDP and TCP 53) to CoreDNS at `10.96.0.10`.
- TCP 5432 to PostgreSQL at `10.96.0.15`.
- TCP 443 to Caddy at `10.96.0.16`.
- TCP 443 to `motet-tap-https` at `10.96.0.17`. The pod redirects HTTPS
  connections for the node IP to this Service before filtering packets.
  HAProxy routes only the PDS, tenor and their handle names. It rejects
  other TLS names instead of forwarding them to NetBird.
- Tap replies on established incoming TCP connections to port 2480.

The rules block [special-use IPv4 ranges][iana] and direct access to the
node. This deployment is IPv4-only, and new IPv6 traffic is denied.
The rules do not inspect HTTP, verify TLS, or authenticate Tap API clients.
Keep Tap's admin password and do not expose its Service at the public edge.
A fetch can still reach the explicitly allowed infrastructure ports; keep
PostgreSQL authentication and the DNS service in place. The pod resolves
`tenor.motet.at` to Caddy's ClusterIP so Tap can backfill Motet's own Worlds
while its TLS client still verifies the public hostname. The firewall does not
restrict the requested hostname on that port. Caddy must serve only public
Motet endpoints on this listener; do not attach management routes to it.

The rules depend on kube-proxy translating Service IPs outside the pod and on
this being a **single-node** cluster. Before adding nodes, public LoadBalancer
addresses, external Service addresses, or a VPN using public addresses, deny
their addresses in these rules. Check the rules before changing CoreDNS, the
PostgreSQL or Caddy Service, or the CNI. Node-local DNS, for example, needs a
new exact DNS exception. Use a policy-capable CNI if these addresses become
dynamic.
Flannel alone does not enforce Kubernetes `NetworkPolicy`, and an optional HTTP
proxy would not protect a client that connects directly.

Apply the [player edge](../edge/players/) before updating Tap. Verify that
`motet-tap-https` selects the router pod and has port 9444 in its endpoints.
Check that the firewall init container exits successfully and Tap is ready.
From the Tap network namespace, verify a DNS
lookup, the database socket, and HTTPS to the configured PLC directory and relay.
Check HTTPS with assigned player and World hostnames through the private
listener. An unknown TLS name on the same address must not reach NetBird.
Check that loopback, link-local, a different ClusterIP, every other node port,
IPv6, and a public non-443 port are blocked. Use disposable test endpoints
rather than sending test traffic to unrelated hosts. From AppView, check the
normal authenticated Tap connection; a passing outbound check alone would miss
a rule that blocked those replies. Do not add a tooling sidecar to the pod.

[iana]: https://www.iana.org/assignments/iana-ipv4-special-registry/
