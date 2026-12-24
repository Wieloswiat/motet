# Motet application workloads

The OVH rollout supplies the namespaces, PostgreSQL, S3, ingress, and image
pins. This base supplies the four Deployments, their ClusterIP Services, and
shared signup configuration. Apply the rollout overlay, not this base, to enable
Tap with its egress firewall. The AppView, tenor, and Tap each run one replica.
Do not scale them without revisiting their writer and delivery contracts.

## Credentials

Create these Secrets before applying the rollout. Do not put their contents
in Git. The same Tap password must be present in both namespaces.

| Namespace            | Secret               | Keys                               |
| -------------------- | -------------------- | ---------------------------------- |
| `motet`              | `motet-appview-keys` | `oauth-signing-key`, `session-key` |
| `motet`              | `motet-tenor-keys`   | `master-key`                       |
| `motet`, `motet-tap` | `motet-tap-auth`     | `admin-password`                   |

Use a P-256 private scalar for the OAuth signing key and independent random
32-byte values for the session and master keys. The service files accept raw
bytes or standard base64 text. Back up these keys outside the cluster. Without
the tenor master key, Worlds on that tenor cannot sign again even if the bucket
survives. Keep the keys across restarts and image changes.

The state bootstrap supplies `motet-postgres`, `motet-appview-s3`, and
`motet-tenor-s3` in `motet` and `motet-tap-db` in `motet-tap`. AppView applies its
PostgreSQL migrations on startup. Pin the AppView, tenor, web, and Tap images to the
same source revision in the rollout overlay. The AppView and tenor need images
that support `MOTET_S3_ALLOW_HTTP`, which applies only to their private S3
endpoints. Do not enable `MOTET_ALLOW_PRIVATE_NETWORK` in production.

## Signup provider

Set `MOTET_APPVIEW_DEFAULT_PDS` in `app/kustomization.yaml` to the HTTPS origin
of the signup provider. The generated ConfigMap supplies the same setting to
both services: the web server displays its hostname, and AppView starts OAuth
signup with that provider. Existing users still sign in through their own
account host.

## Public routes

- Route `https://motet.at/xrpc/*` and `https://motet.at/oauth/*` to
  `motet-appview:2583`. Route the other web requests to `motet-web:3000`.
- Route `https://tenor.motet.at` to `motet-tenor:2584` with WebSocket upgrades
  for the firehose. Route `https://*.worlds.motet.at/.well-known/atproto-did` to
  the same service and preserve the original `Host` header.
- Keep `motet-tap:2480` private. Tap reads from the public Bluesky relay, sends
  events through `/channel`, and keeps them until AppView acknowledges them.

## Tap discovery

Use Motet's Tap image, which can track several exact `TAP_SIGNAL_COLLECTIONS`.
The deployment discovers repos with a public World declaration, post, scene,
profile or character. The output filters do not discover repos; keep
`TAP_FULL_NETWORK=false` to avoid backfilling the entire relay.

The OVH overlay also sets `TAP_HOSTED_PDS` for the tenor and player PDS.
Tap checks their public repo lists even when the relay has missed a commit.
It verifies the DID, host and signed repo before using a snapshot. A missing
list entry is not a deletion. A snapshot can miss intermediate versions and
is not a backup. Other providers still depend on the public relay. Monitor
Tap's PostgreSQL and outbox growth.

If discovery misses a repo, an operator can enroll its verified DID using
Tap's authenticated `POST /repos/add` through a private port-forward:

```sh
kubectl -n motet-tap port-forward service/motet-tap 2480:2480
# In another terminal, curl prompts for the Tap admin password.
curl --fail-with-body --user admin http://127.0.0.1:2480/repos/add \
  --header 'Content-Type: application/json' \
  --data '{"dids":["did:plc:<verified-player-did>"]}'
```

A successful enrollment queues a backfill. Verify that the repo becomes active
and that the AppView exposes a real record; Pod readiness does not check either.
