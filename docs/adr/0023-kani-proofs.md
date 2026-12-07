# 0023. Run non-blocking Kani proofs on small pure functions

Status: Accepted

## Context

`spaces::serving::decide` decides whether a reader's access check is recent
enough to serve private content. Property tests sample boundaries and random
clocks, while bounded model checking can check every `u64` input combination on
a small loop-free function.

[testing.md](../testing.md) originally named [Creusot](https://creusot.rs/) as
a candidate alongside [Kani](https://model-checking.github.io/kani/). A small
out-of-workspace Creusot pilot was tried on `decide` and then removed: it
required maintaining a duplicate crate outside the Cargo workspace, Why3/SMT
solver plumbing, contract macros and a second pinned nightly toolchain to prove
the same timestamp arithmetic Kani checks directly on the production
`motet-spaces` function.

## Decision

Keep Kani (`proofs` in `devenv` and CI, pinned in `nix/pkgs/kani.nix`) for
small, loop-free or tightly bounded pure functions, and drop Creusot.

- Verify the production Rust function directly (`crates/spaces/src/serving.rs`),
  never a copied model in a scratch crate.
- Keep the CI `proofs` job visible but non-blocking for image publication:
  image builds depend on `checks` and `gate`, so nightly-compiler or CBMC
  packaging churn does not block releases. Never silence a failing harness to
  make `proofs` green; `target/kani/proofs.json` must record all expected
  harnesses passing.
- Scope Kani strictly to small pure decision or arithmetic functions. Do not
  attempt formal proofs of async services, SQL queries, storage logs or network
  protocols; property, integration and fault tests cover those boundaries.

## Cost and limits

`nix/pkgs/kani.nix` pins Kani 0.68.0, CBMC and the nightly Rust compiler Kani
requires (x86_64 Linux, aarch64 Linux and aarch64 macOS), while production code
continues to build with `rust-toolchain.toml`.

Passing harnesses establish only what their assertions state under Kani and
CBMC: for `decide`, revocation refusal, future-clock rejection and the exact
inclusive freshness deadline across all `u64` timestamps and bounds. They do
not prove that callers supply monotonic clocks or enforce `PrivateResponse` on
every route.

## Revisit when

Compiler upgrades make Kani's nightly pin too costly to maintain, a required
host platform lacks upstream support, or an inductive loop invariant in pure
code cannot be checked within a practical unwinding bound.
