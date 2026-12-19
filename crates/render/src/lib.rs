//! Typst rendering, as a worker process.
//!
//! Post bodies are Typst source written by anyone, and Typst is a
//! programming language (with WebAssembly plugins loaded from raw bytes), so
//! rendering runs in a separate process whose limits are the execution
//! boundary, not any check on the source:
//!
//! - `world`: what a post can reach while compiling. Its own source, the
//!   bundled fonts, packages from Motet's mirror, and a fixed date. No other
//!   files, no network, no environment.
//! - [`job`]: the request and response, and the [`job::RenderKey`] a render
//!   is cached under (compiler, renderer and policy versions included).
//! - `worker`: the child's side: apply OS limits, read one job, compile,
//!   answer, exit.
//! - [`supervisor`]: the parent's side: spawn a worker per job, enforce wall
//!   clock and output size, turn crashes into errors.
//!
//! Workers emit static SVG by default. Prose previews instead use an inert
//! tree of text and semantic elements. They are never cached as SVG.
//! See `docs/adr/0027-typst-rendering.md`.

pub mod job;
pub mod supervisor;
#[cfg(feature = "worker")]
pub mod worker;
#[cfg(feature = "worker")]
pub mod world;
