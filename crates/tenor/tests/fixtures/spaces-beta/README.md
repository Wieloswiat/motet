# Spaces public beta interoperability

The fixture uses the released `@atproto/space` 0.1.0 JavaScript SDK from the
[reference PDS 0.6.1 source tree](https://github.com/bluesky-social/atproto/tree/fe4a2fe44c68303678977f40a54aa5656421ab9a/packages/space).
It uses freshly generated keys and an in-memory tenor. No accounts, running
services, or network access are needed for the test itself.

Run `spaces-interop` in the dev shell. The CI gate runs the same command.
It installs the fixture's frozen pnpm lockfile and opts into the
`spaces-beta-interop` Cargo feature. The default Rust suite does not install
or run Node packages.
