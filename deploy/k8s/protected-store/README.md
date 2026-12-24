# AppView protected archive on kourai-ovh

Add `../protected-store` to the OVH overlay’s `components` list. Keep the
AppView at **one replica** with strategy `Recreate`. This component needs
native Kubernetes sidecars. It does not change signup, consent, request
budgets or members-play flags.

AppView still uses the ordinary archive. Its protected client separately
uses `http://127.0.0.1:8334` in the same pod. No Service or proxy should
publish any SeaweedFS port. The local master and filer are administrative
interfaces: do not run untrusted containers or forward ports into this pod.
The sidecar gets only its own S3 configuration. The single identity has
Read, Write and List for `motet-protected`, not Admin. Only AppView gets
the staged client JSON and both raw 32-byte archive keys at runtime. The
init container checks the volume binding and copies these files at mode
`0600` into memory. Neither the shared S3 server nor its credentials change.

The pinned SeaweedFS 4.56 image uses `/data/filerldb2` for filer metadata,
regardless of its working directory. Mount the whole protected claim at
`/data` in the sidecar. `/data/weed` holds the volume files. Preserve both
directories and the binding and startup markers at the claim root. The
verification pod sees that same root at `/state`.

## First installation only

Check the [node](../README.md), available resources and free disk space.
The sidecar adds 250m CPU and 512 MiB of memory requests with a 2 GiB
memory limit. Sixteen 512 MiB volumes leave space for filer metadata and
compaction in the 12 GiB request. The `Retain` claim is on the same Talos
disk as other stores. **Its capacity is not a quota or a backup.**

From the repository root, before the first apply of the extended overlay:

```sh
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl get nodes -o wide
python3 deploy/k8s/protected-store/bootstrap.py --kubeconfig "$KUBECONFIG"
```

This creates `job/motet-protected-store-directory` in `motet-release`.
It refuses an existing `/var/motet/data/protected-store`, even if empty.
The job receives a fingerprint, not the keys.
After it succeeds, the tool creates the immutable `motet/motet-protected-store`
Secret via stdin. Never apply `prepare-volume.yaml` directly. Do not retry
an interrupted installation: inspect the job and resource names first.
Never print the Secret or delete the directory, claim, job or Secret to
force a retry. If data exists, recover its matching Secret, not new keys.

## Verify the volume after bootstrap and each node restart

Run this **after** the directory job and Secret creation, before the first
release. Repeat it after rebooting `kourai-ovh`. On Talos, kubelet can miss
the child path even though a container mounting the parent sees it. This
standalone pod requests `DirectoryOrCreate` on the exact child. Kubelet can
create the mount point, but the container only reads it as UID 65534.
It must find the original binding file and `weed` directory. AppView’s init
container still verifies the binding against the actual Secret.

```sh
set -eu
export KUBECONFIG="$HOME/.config/talos-ovh-ksb/kubeconfig"
kubectl get nodes -o wide
probe=$(kubectl -n motet-release create -f deploy/k8s/protected-store/verify-volume.yaml -o name)
kubectl -n motet-release wait --for=jsonpath='{.status.phase}'=Succeeded --timeout=120s "$probe"
kubectl -n motet-release logs "$probe"
kubectl -n motet-release delete "$probe"
```

The log gives the directory’s device and inode for comparison with the same
path on the same boot. On failure, stop and check the node and mounts.
Never initialize an empty replacement or rerun credential bootstrap.

## Release and checks

Use the normal OVH release procedure. Inspect `kubectl kustomize deploy/k8s/ovh`
before applying. The overlay supplies the PV and PVC, not the Secret or job.
The first startup creates the bucket through the local master. After that,
a missing bucket must fail startup, not create an empty replacement. AppView
performs a signed list before it starts its writer.

Verify the PVC is bound, the `protected-store` sidecar is ready and the
AppView rollout succeeds. Check all storage listeners bind only to loopback.
Confirm anonymous and unrelated principals cannot read or write the bucket.
Test authorized private reads and writes across a restart, plus nonmember
denial. Allow graceful shutdown. Especially after an abrupt stop, listing
the bucket does not mean previously written objects can be read.

For an offline rebuild, stop the serving pod first. Use the same volume,
sidecar and `MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG` with the original keys.
Never start two writers against the claim. A digest rollback cannot revert
private archive records or database migrations.

The [ordinary backup](../state/README.md) does not capture this directory
or Secret. Losing either can make private history unrecoverable. Off-node
backup and restore verification are separate operational work.

For local staging tests, use Python 3.11+ and BusyBox. No cluster is needed:

```sh
python3 -B deploy/k8s/protected-store/test_store.py -v
```
