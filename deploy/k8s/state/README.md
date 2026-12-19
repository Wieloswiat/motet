# Motet state on kourai-ovh

This is local state for a single-node prerelease. It survives pod replacement
and node reboot; it does not survive losing the node or resetting its Talos
EPHEMERAL partition. The two retained local volumes are directories on the
same XFS filesystem at `/var/motet/data`. Their capacities are not quotas.
Monitor free space on the node: state, images and kubelet share that disk.

Before accepting data that cannot be lost, back up PostgreSQL, the full
SeaweedFS store (including its filer metadata), and the Secrets outside the
node. Test restoration. The archive alone does not restore AppView service
state, and the tenor bucket is not usable without its original master key.
Do not delete the claims or run competing instances against these directories.

## First deployment

Apply the `motet`, `motet-tap` and privileged `motet-release` namespaces first.
From the repository root, target the OVH kubeconfig explicitly:

```sh
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
python3 deploy/k8s/state/bootstrap-secrets.py --kubeconfig "$KUBECONFIG"
kubectl apply -f deploy/k8s/state/local-directories.yaml
kubectl -n motet-release wait --for=condition=complete job/motet-local-directories --timeout=120s
kubectl apply -k deploy/k8s/state
kubectl -n motet rollout status deployment/postgres --timeout=300s
kubectl -n motet rollout status deployment/seaweedfs --timeout=300s
```

The credential bootstrap creates missing Secrets, not replacements. It
refuses to create state credentials once either state PV or PVC exists.
Store an encrypted copy of the credentials before deploying the apps. Do
not commit Secret exports. If initialization failed on a nonempty volume,
inspect the database logs and repair or restore the existing state rather
than deleting files to make the image's first-start script run again.

## Internal endpoints

- PostgreSQL: `postgres.motet.svc.cluster.local:5432` (`10.96.0.15`, reserved
  here for Tap's egress rules). AppView and Tap use separate databases and
  roles. AppView's URL is `motet/motet-postgres:database-url`; Tap's URL is
  `motet-tap/motet-tap-db:database-url`.
- S3: `http://seaweedfs.motet.svc.cluster.local:8333`, only inside the cluster.
  AppView's key can access `motet-archive`; the tenor's key can access
  `motet-tenor`. The pod exposes only the authenticated S3 HTTP port; master,
  filer, volume and auxiliary gRPC listeners remain on its loopback address.

## Off-node backup and isolated restore

Use this **only during approved downtime** on an initialized installation.
It is a physical copy, not a live snapshot. Use a trusted off-node Linux
host with Python 3.13+, `age`, `kubectl` and the repository checkout. Set
`AGE_RECIPIENT` to the verified public recipient, not the identity. Choose a
new `CANDIDATE` directory name in private off-node storage outside the checkout.
Keep the age identity offline and preserve the previous verified backup.

### Stop writers and capture

Record the deployed revisions, image digests and replica counts. Pause
rollouts, maintenance jobs and other writers. Announce downtime and drain
requests before stopping the apps. Do not mount the host paths elsewhere.
From the repository root:

```sh
set -euo pipefail
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl get nodes -o wide
kubectl get node kourai-ovh -o jsonpath='{.status.addresses[*].address}' | grep -qwF 51.77.216.114
kubectl -n motet scale deployment/motet-web deployment/motet-appview deployment/motet-tenor --replicas=0
kubectl -n motet-tap scale deployment/motet-tap --replicas=0
kubectl -n motet wait --for=delete pod --timeout=300s \
  -l 'app.kubernetes.io/name in (motet-web,motet-appview,motet-tenor)'
kubectl -n motet-tap wait --for=delete pod --timeout=300s -l app.kubernetes.io/name=motet-tap
kubectl -n motet scale deployment/postgres deployment/seaweedfs --replicas=0
kubectl -n motet wait --for=delete pod --timeout=300s \
  -l 'app.kubernetes.io/name in (motet-postgres,motet-seaweedfs)'
(
  kubectl create -f deploy/k8s/state/backup-reader.yaml
  trap 'kubectl -n motet delete pod motet-state-backup --wait=true' EXIT
  kubectl -n motet wait --for=condition=Ready pod/motet-state-backup --timeout=120s
  python3 deploy/k8s/state/state_recovery.py --output "$CANDIDATE" backup \
    --kubeconfig "$KUBECONFIG" --recipient "$AGE_RECIPIENT"
)
```

The temporary pod mounts each claim read-only as its usual user. It expires
after three hours. The tool checks both state deployments, claim users and
Secret values before and after streaming. The checks cannot fence other
writers. Never force-delete a pod to get past a failed shutdown. Neither
script scales or restarts services. Confirm the reader is gone. Resume the
recorded replica counts for PostgreSQL and SeaweedFS first, wait for both
to be ready, then resume the apps. Leave unrelated services alone.

The script needs read access to the state deployments, pods and all ten
Secrets from `bootstrap-secrets.py`, plus exec into the reader. Do not log
Secret responses. Keep `postgres.tar.age`, `seaweedfs.tar.age` and
`keys.json.age` together in access-controlled, versioned storage. The last
file binds the encrypted archives by SHA-256 to their credential set. Age
protects confidentiality and detects damage, not the sender or freshness.
These copies do not cover the [player PDS](../player-pds/README.md), edge
certificates, cluster configuration or any future external evidence store.

### Restore check

Retrieve the candidate on an isolated Linux machine without network access.
Use a dedicated non-root account, an encrypted disposable disk large enough
for both volumes and PostgreSQL 18's `pg_checksums` on `PATH`. `AGE_IDENTITY`
is a path to the age identity file; `RESTORE` is a new directory name on the
private disk outside the checkout and candidate.

```sh
python3 deploy/k8s/state/state_recovery.py --output "$RESTORE" restore \
  --backup "$CANDIDATE" --identity "$AGE_IDENTITY"
```

Require exit status zero. Both commands refuse existing outputs. Quarantine
any interrupted outputs and start again in a new directory. The restore
checks the credential set and both ciphertexts. It requires a clean,
checksummed PostgreSQL 18 store at `18/docker` with 16 MiB WAL segments. It checks
for volume data and index pairs and the eight `filerldb2` partitions'
current manifests. It rejects links and special files. It does not support
external tablespaces, remote object storage or other filer layouts. Review
these assumptions on upgrades.

`$RESTORE/state` is **plaintext**. Never install it over live volumes.
For a full drill, use a separate, disposable environment with no route to
public peers or production. Preserve modes and set ownership recursively on
new, empty test volumes only:

- `postgres/` → `/var/lib/postgresql`, UID/GID 999.
- `seaweedfs/` → `/data`, UID/GID 65534. Keep the entire tree, not just
  `.dat` files. Never create missing buckets as part of this test.
- `keys.json` is a Kubernetes Secret List for `motet` and `motet-tap`.
  Supply the original values privately to the isolated services. Never run
  credential bootstrap against restored data.

Use the recorded image versions, not a fresh initialization. Confirm both
roles can read the original `motet` and `tap` databases. Compare AppView
service state, Tap cursors, and known objects in both S3 buckets with the
pre-shutdown originals. Check tenor can reopen its shards with the original
master key and read a known World. Do not connect this copy to live peers.
Destroy the temporary disk after the drill.

Run the disposable archive tests locally with `age-keygen`, BusyBox and
PostgreSQL 18's `initdb` and `pg_checksums` on `PATH`:

```sh
python3 -B deploy/k8s/state/test_state_recovery.py -v
```

These tests use a fresh, stopped PostgreSQL fixture and simulated filer
files. They do not start services or establish production recoverability.
Scheduling off-node copies and completing the full restore drill remain
operator work.
