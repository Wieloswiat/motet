# Invited player accounts on OVH

This overlay runs one production PDS on the existing retained volume. The
[staging overlay](../player-pds/) alone stops the PDS. Do not apply it to a
running service. Neither overlay rotates keys or removes an existing Service.

Use the explicit `kourai-ovh` kubeconfig. First provision the original PDS
keys, volume and mail Secret as described in the staging runbook. Before
activation, verify that invitations and email verification are required and
that migrations are off. Keep the PDS behind the [player edge](../edge/players/):
it trusts one sanitized forwarding hop. Never expose port 4800 or 4801 outside the
cluster. The node and the other workloads on its pod network are trusted.

The `motet-player-operators` ConfigMap in `motet` must contain the
`invite-issuers` key. Initially set it to an empty string. To authorize an
operator, confirm their mailbox and verify their DID against the account and
the reciprocal handle records. Use the DID, never the handle, in the
comma-separated list. Operators can list, issue and revoke signup codes in
**Settings → Manage invites**. A code allows one signup by default. Choose
up to 100 signups for a group. Revoking a shared code closes all remaining
slots without removing accounts. Operators have no general PDS administration rights.
Keep the PDS invitation and administration XRPCs blocked at the public edge.

Report review is a separate permission. Put verified reviewer DIDs in the
optional `report-reviewers` key of the same ConfigMap. Restart AppView to
load changes. Reviewers see who reported whom, the reason and any note.
A reviewer cannot review their own report or one about their account.
If nobody else can review it, Motet refuses the report. Leaving this key
empty or absent disables new reports without removing existing reports.

Set the context below before any command. Both AppView and the invitation
sidecar need the same independent password. Create it **once**, before either
rollout, if `motet-invitations` does not already exist:

```sh
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl config current-context  # admin@kourai-ovh
set -o pipefail
openssl rand -hex 32 | tr -d '\n' | kubectl -n motet create secret generic motet-invitations --from-file=password=/dev/stdin
```

Only the PDS pod holds `PDS_ADMIN_PASSWORD`. Its sidecar accepts the separate
invitation password on the private Service (port 4801) and calls the PDS on
loopback. Pin the sidecar to the same AppView digest as `../ovh` and check its
`invite-proxy` subcommand before restarting the PDS. If either container
cannot start, the entire Service loses its endpoint.

After changing operators, restart **all three** deployments. For removals,
restart `motet-appview` first and wait for rollout. Check that the removed
operator cannot list or create invites (403, or 404 for an empty list).
Restart `motet-web` and `motet-player-pds` too. Each reads the allowlist only
at startup. Rotating the invitation password requires restarting both its
consumers.

```sh
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl diff -k deploy/k8s/player-invited
kubectl apply -k deploy/k8s/player-invited
kubectl -n motet rollout status deployment/motet-player-pds
```

Check the issuer, invite requirement and handle domain after each release.
Test real signup and password recovery before inviting players. Do not share
signup URLs: anyone with the link may finish signup. Revoke unused leaked
invitations immediately in **Manage invites**. Never replace keys on a retained
volume. Until off-node backups are enabled, a lost node can permanently
lose all accounts and Worlds.
