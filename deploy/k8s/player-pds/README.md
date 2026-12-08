# Player account host

`pds.motet.at` hosts personal accounts with handles such as
`alice.player.motet.at`. The tenor hosts Worlds, not player accounts.

This overlay stages the pinned Rust PDS on `kourai-ovh`. It does not enable
signup: the Deployment has zero replicas, binds only to pod loopback, and
has no Service or public route. Applying the ordinary `ovh` overlay does
not change this host. Leave `MOTET_APPVIEW_DEFAULT_PDS` unchanged until the
public signup and recovery checks pass.

## First installation

Use the explicit OVH kubeconfig from the [node runbook](../README.md).
Provision the keys **before** the volume. Never replace keys for an existing
account store. The JWT secret, admin password and PLC rotation key belong
in `motet/motet-player-pds-keys`. Keep its encrypted recovery copy off the
node; neither that copy nor an empty disk is a backup of account data.

Set `AGE_RECIPIENT` to the operator’s public age or supported SSH recipient
and `BACKUP_FILE` to a new path outside the checkout. Install `age` on the
operator machine. From the repository root:

```sh
kubectl apply -f deploy/k8s/player-pds/prepare-volume.yaml
kubectl -n motet-release wait --for=condition=complete --timeout=90s \
  job/motet-player-pds-directory
python3 deploy/k8s/player-pds/bootstrap-keys.py --kubeconfig "$KUBECONFIG" \
  --recipient "$AGE_RECIPIENT" --backup "$BACKUP_FILE"
kubectl apply -k deploy/k8s/player-pds
kubectl -n motet get pvc,deploy motet-player-pds
```

If Secret creation fails after encryption, do not generate keys again. Check
for the Secret by name. If absent, restore the original with `age -d -i
"$AGE_IDENTITY" "$BACKUP_FILE" | kubectl create -f -` (enable shell
`pipefail`); never print the decrypted manifest.

The claim is prebound to a `Retain` PV. Its capacity is a scheduling value,
not a disk quota. The node disk holds the SQLite databases, actor repositories,
blobs and server keys; one writer may mount it at a time.

## Mail and private startup

Provision `motet/motet-player-pds-mail` through a secret channel. Both fields
are required:

- `PDS_EMAIL_SMTP_URL`: Cranemail's authenticated TLS submission URL. Use
  `smtps://` or required STARTTLS (`smtp://…:587?tls=required`).
- `PDS_EMAIL_FROM_ADDRESS`: the sender verified with Cranemail.

Do not commit the URL, put it on a command line, log email bodies, or use a
placeholder SMTP server to satisfy the startup check. Invitations, signup
email verification and password recovery must work with a real mailbox.

Once mail and the keys are installed, scale to **one** replica for a private
check. `kubectl port-forward` is sufficient; do not expose port 4800. Check
`/_ready`, `/.well-known/oauth-authorization-server`, and
`/xrpc/com.atproto.server.describeServer`. Expect the HTTPS issuer
`https://pds.motet.at`, invite-only signup, and `.player.motet.at`.
A green readiness check does not verify mail delivery. Return to zero when
the check is complete.

## Recovering account data

Stop the writer and wait for its pod to terminate before reading the volume.
Archive the **whole** `/state` directory, including actor stores, blob data,
SQLite sidecars and generated keys. Stream `tar -C /state -cf - .` into
`age` with shell `pipefail`, using a new output file on another host. Keep
only a completed, verified ciphertext. Escrow the bootstrap keys separately.

Restore into an empty volume, never over the active store. Decrypt straight
into `tar` as UID/GID 65534, preserving modes. Require `PRAGMA integrity_check`
to return `ok` for every SQLite database before starting the restored host.
Check the same issuer keys, player DID, repository head and blob bytes, then
sign in and publish a new record using the restored account.

This path was exercised with a disposable account on an isolated local PDS,
not on a populated OVH volume. Scheduled off-node copies and a restore from
one of those copies are still required.

## Before changing the public signup destination

- Back up the entire stopped store and its bootstrap keys to separate,
  encrypted off-node storage. Restore onto an empty volume, check SQLite
  integrity, then verify the same signing identity, account, repo and blob.
  Restore an empty or disposable test host before accepting real players.
- Route `pds.motet.at` to the PDS and `*.player.motet.at` **only** to the
  handle lookup (`/.well-known/atproto-did`). Obtain certificates only for
  assigned handles, or use a DNS-validated wildcard certificate. Leave
  NetBird's default TLS route and Motet World handle routing intact.
- Preserve the real client IP across the TLS router and Caddy before enabling
  proxy trust. Keep admin/invite issuance private and verify rate limiting
  applies per client. Do not copy the local network's development settings.
- Verify delivery of a signup email and a password reset; complete both with
  an invited test account. Check reciprocal handle/DID resolution, public
  relay discovery and a Motet signup, sign-out and sign-in. Then change the
  shared signup provider in `../app/kustomization.yaml`.
