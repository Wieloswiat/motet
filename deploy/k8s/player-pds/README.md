# Player account host

`pds.motet.at` hosts personal accounts with handles such as
`alice.player.motet.at`. The tenor hosts Worlds, not player accounts.

This overlay stages the pinned Rust PDS on `kourai-ovh`. It does not enable
signup: the Deployment has zero replicas, binds only to pod loopback, and
has no Service or public route. **Do not apply this overlay alone to a
running PDS.** Use [player-invited](../player-invited/) for the live service.
The `ovh` overlay points Motet at this PDS but does not deploy it.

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

## Moving a player to a different handle

Keep signup under `.player.motet.at`. For a player who controls another
name, verify its `_atproto` TXT record points to their existing DID.
Never grant operator rights to a handle.

1. Run `network-smoke` on the candidate. A reserved name must be unavailable
   both at signup and when another player changes handles.
2. From the private PDS admin interface, reserve the old handle with
   `com.atproto-crates.pds.admin.addDenylistEntry` (`kind: handle`). Check
   `checkDenylist` before moving the account. Keep admin credentials in the
   PDS pod. Never expose the admin routes through the public edge.
3. Use `com.atproto.admin.updateAccountHandle` with the original DID. On an
   uncertain result, check the PDS and PLC directory before doing anything
   else. The new name must resolve to the DID and the DID must claim that
   name. Check that the old name is still reserved.

The PDS uses `PDS_JWT_SECRET` to look up reservations. If that secret must
change, re-add and verify the reserved names before reopening the service.
Keep a private operator list: the database cannot reconstruct the names.
Do not roll back to an image that ignores reservations on rename. A local
restore cannot undo a public PLC change.

## Recovering account data

Run `recovery.py` on a trusted Linux operator host **off the node**. Use
Python 3.13+ with SQLite, `age`, and the repository root as the working
directory. Choose new output paths in private directories outside the checkout.
Keep the age identity offline, separate from the backup. Retain the original
bootstrap escrow as well. A copy on the Talos disk cannot survive node loss.

### Capture during approved downtime

Use the explicit OVH kubeconfig and check the node first. Set `AGE_RECIPIENT`
to the verified public recipient and `CANDIDATE` to a new off-node directory
name. An uninitialized PVC has nothing to back up. For an initialized host,
pause deployments and other writers. Scale the PDS to zero and wait for its
pod to disappear. Do not mount the underlying host path separately. The
script checks the deployment, claim users and Secret before and after the
stream; those checks are not a lock. It does not scale or restart the host.

```sh
set -euo pipefail
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl get nodes -o wide
kubectl get node kourai-ovh -o jsonpath='{.status.addresses[*].address}' | grep -qwF 51.77.216.114
kubectl -n motet scale deployment/motet-player-pds --replicas=0
kubectl -n motet wait --for=delete pod --timeout=120s \
  -l app.kubernetes.io/name=motet-player-pds
(
  kubectl create -f deploy/k8s/player-pds/backup-reader.yaml
  trap 'kubectl -n motet delete pod motet-player-pds-backup --wait=true' EXIT
  kubectl -n motet wait --for=condition=Ready pod/motet-player-pds-backup --timeout=120s
  python3 deploy/k8s/player-pds/recovery.py --output "$CANDIDATE" backup \
    --kubeconfig "$KUBECONFIG" --recipient "$AGE_RECIPIENT"
)
```

The temporary pod mounts only the stopped claim, read-only. It expires after
one hour. Check that the pod was deleted before resuming the previous replica
count. Leave a staged host at zero. Do not add this pod to either overlay.

The operator needs `kubectl` access to read the deployment, pods and
`motet-player-pds-keys`, and to create, exec into and remove the reader.
`state.tar.age` covers all of `/state`, including SQLite sidecars and generated
keys. `keys.json.age` contains the three bootstrap values and the SHA-256 of
the encrypted archive. Keep the two ciphertexts together. Never log `kubectl`
responses or decrypted data. Escrow mail credentials separately. Encryption
protects confidentiality and detects damage; it does not authenticate the
sender or prevent a rollback. Use access-controlled, versioned storage.

### Verify on a separate, isolated host

Retrieve the candidate from storage. Use a disposable, encrypted disk with
space for the whole store. Run as UID/GID 65534 in an isolated environment
with no network access or other users. Grant only that user access to the
candidate and age identity. Set `AGE_IDENTITY` to the identity **file path**
and `RESTORE` to a new directory name on that disk. Never restore in place.

```sh
python3 deploy/k8s/player-pds/recovery.py --output "$RESTORE" restore \
  --backup "$CANDIDATE" --identity "$AGE_IDENTITY"
```

Require exit status zero. `restore` checks the pair, rejects links and
unexpected tar members, and runs `PRAGMA integrity_check` on every `*.sqlite`
file. It checks issuer and account key files, actor commits, local blob sizes
and public and Space blob references against the pinned SQL layout. Only for
an initialized test host with **no** accounts, add `--allow-empty`. Recheck
these assumptions on PDS upgrades. Both commands refuse existing outputs.
An interruption can leave partial files: quarantine them, never resume from
them. Keep the previous verified backup until a new one passes the drill.

The output is **plaintext**: `state/` and a private `keys.json` Kubernetes
Secret manifest. Do not apply it to a live cluster. File checks cannot show
that keys sign for the right accounts. On an isolated PDS with a disposable
account, compare issuer keys, player DID, repository head and blob bytes
against the originals. Sign in, publish a new record and check its signature.
Never allow a restored copy to contact public peers, PLC or real mailboxes.
Destroy the temporary disk after the drill.

For the local archive checks alone, install `busybox` and `age-keygen` too:

```sh
python3 -B deploy/k8s/player-pds/test_recovery.py -v
```

These tests use disposable SQLite fixtures, not a cluster or PDS. A separate
manual drill exercised a disposable account on a local PDS. Scheduled off-node
copies and a restore from a populated OVH volume are still required.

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
  relay discovery and a Motet signup, sign-out and sign-in. Check the shared
  `motet-signup` ConfigMap in the rendered `ovh` overlay. Its override in
  `../ovh/kustomization.yaml` selects `https://pds.motet.at` for both AppView
  and web. Keep the provider in the shared `app` base unchanged.
