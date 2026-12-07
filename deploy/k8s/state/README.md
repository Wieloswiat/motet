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
