# Motet

Play-by-forum roleplaying on atproto. People's posts and characters live in
their own repositories; each World is a group account hosted by a **tenor**,
which admits posts into the World's scenes and hosts its Spaces. Motet's
**AppView** indexes public Worlds and checks access to members-only scenes
before serving them to the web app.

The design is in [docs/architecture/overview.md](docs/architecture/overview.md);
the decisions behind it are in [docs/adr](docs/adr/README.md).

## Getting started

The native devenv shell supplies toolchains, PostgreSQL with pg_search,
S3 storage, and a [local atproto network](docs/local-network.md). `tls-setup`
uses sudo to change local DNS, CA trust and port permissions; read the
[host setup](docs/local-network.md#host-setup) before running it, and record
the previous port setting. With [nix](https://nixos.org) and
[devenv](https://devenv.sh/getting-started/) 2.4.0 and optionally
[direnv](https://direnv.net):

```sh
direnv allow          # or: devenv shell
tls-setup             # local DNS, port 443 and CA trust; uses sudo, rerun after reboot
devenv up             # PostgreSQL, storage, local network, tenor, AppView and proxy
```

In another dev shell, start the web upstream and open
[`https://motet.test`](https://motet.test):

```sh
pnpm --filter @motet/web dev --host 127.0.0.1 --port 4174 --strictPort
```

The local network exposes the PDS, tenor, PLC directory, relay and Tap at
`https://pds.motet.test`, `https://tenor.motet.test`,
`https://plc.motet.test`, `https://relay.motet.test` and
`https://tap.motet.test`. The web server runs separately; the proxy routes
AppView requests and web pages through `https://motet.test`.

Run `tests` for the default suites. Run `tests-integration` with `devenv up`
running, or stop the stack and run `devenv test` to start its services for the
full CI gate. Stop the separate web server first: Playwright starts its own
preview on port 4174. Both commands require TLS setup as above. The
[local network guide](docs/local-network.md) describes host changes, CA and
browser trust, DNS, service origins and how to reset state.

`devenv info` lists every command. The ones used day to day:

| Command                          | What it does                                                                                    |
| -------------------------------- | ----------------------------------------------------------------------------------------------- |
| `fmt`                            | Format Rust, Nix, TOML and the web packages                                                     |
| `lint`                           | Clippy and rustdoc (warnings are errors), cargo-deny, typos, workflow and web lint, type checks |
| `tls-setup`                      | Set up local HTTPS, DNS and CA trust before starting the network                                |
| `tls-teardown`                   | Remove the local wildcard DNS route and dummy interface                                         |
| `tests`                          | Pure, property and in-process tests; vitest. No services needed                                 |
| `tests-integration`              | Service-backed tests and Playwright against the complete local stack (needs `devenv up`)        |
| `spaces-interop`                 | Verify a private tenor archive with the pinned public beta JavaScript SDK (no services needed)  |
| `network-smoke`                  | Two local PDS profiles reach the AppView through the relay and Tap (needs `devenv up`)          |
| `lexgen`                         | Regenerate Rust and TypeScript types after editing `lexicons/`                                  |
| `devenv test`                    | The whole CI gate, services included                                                            |
| `stack`                          | The deployment-shaped stack in containers (`deploy/compose.yaml`)                               |
| `ci`                             | Run the CI gate against the running local stack                                                 |
| `audit`, `coverage`              | Check dependency advisories; generate default-suite line coverage                               |
| `mutants`, `mutants-web`, `soak` | Rust and TypeScript/Svelte mutation testing; larger Rust property runs                          |

The web app and AppView share `https://motet.test`; the AppView is the OAuth
client of the user's PDS and accepts both browser session cookies and verified
`atproto-proxy` service tokens on its XRPC API. The web server requires
`MOTET_APPVIEW_PUBLIC_ORIGIN` to name the trusted AppView origin (the dev shell
sets it); it never forwards session cookies to a request's Host header. Give
both the web server and AppView the same `MOTET_APPVIEW_DEFAULT_PDS` at runtime.
The sign-in page displays this provider for signup; without a valid origin it
only offers existing-account sign-in. The [player portal](docs/adr/0029-player-portal.md)
runs on the PDS.

## Playing

- Browse public Worlds on Home or search by name, handle or DID at `/search`.
  Anyone can read public scenes. Sign in to start a World at `/new-world`,
  publish character cards and play. World owners invite players. Posting
  requires both World membership and a place in the cast.
- Members-only play is off by default. In invited mode, players need an active
  account on the configured host. A signup code does not join a World. Use
  `/play/continue` to check hosted Worlds and invitations, then approve access
  to a scene before reading or posting.
- When starting a World, save and verify the encrypted owner key in your
  browser. It protects the World's identity, not its posts or player accounts.
- `/design` contains sample screens. In **Manage → Theme**, open the Theme
  Creator, apply edits to the preview and save the World. The standalone
  `theme-creator` command keeps a browser draft instead.

See [joining a World and playing](docs/architecture/overview.md#joining-a-world-and-playing)
for permissions and limits. The [OVH Kubernetes runbook](deploy/k8s/README.md)
describes a single-node deployment. Without off-node backups, a disk failure
can permanently destroy player accounts and private scenes.

## Layout

```
crates/            Rust: the AppView, the tenor and the libraries they share
  rules/           The World's rules as a pure state machine (admission, places, roles)
  dice/            Dice notation: parser, seeded ChaCha20 roller, limits
  log/             Fenced, group-committed log segments in object storage
  xrpc/            XRPC serving: the fail-closed method registry and service auth
  net/             The one hardened outbound HTTP client; DID resolution
  spaces/          The seam to atproto Spaces: audiences and serving decisions
  render/          Typst rendering in a sandboxed, resource-limited worker
  lexicons/        Rust types generated from lexicons/
  lexgen/          The lexicon code generator (Rust and TypeScript)
  tenor/           The group host binary (one binary + one S3 bucket, no Tap)
  appview/         The AppView binary: indexer, archive, projections, outbox, API
  testkit/         Test support: delivery orders, services from the environment
  acceptance/      Acceptance tests that span several parts
apps/web/          SvelteKit web app
apps/theme-creator/ The Theme Creator, as exported: edits a World's theme record
packages/design/   The design system: tokens, Panda preset, World engine, docs, contrast checks
packages/lexicons/ TypeScript types generated from lexicons/
lexicons/          Motet's lexicons (at.motet.*), the source of truth for records
tools/             Vendored Oxlint anti-slop rules and mutation-report gate
nix/               Rust build and checks (crane), the dev environment (devenv)
deploy/            Container stack and OVH Kubernetes manifests
docs/              Architecture, development standards, testing, decisions
```

## Standards

[docs/development.md](docs/development.md) is how code is written and
reviewed: Google's Rust style guide with Motet's exceptions, the lint policy,
comments that say why, and the review checklist.

## Testing

Tests state properties of the system, not of its functions: replays give the
same state, every consumer agrees on what was admitted, nothing unauthorised
reaches a handler. A test must name the bug it would catch. See
[docs/testing.md](docs/testing.md).

## Licence

MIT. See [LICENSE](LICENSE) and [ADR 0001](docs/adr/0001-licence.md).
