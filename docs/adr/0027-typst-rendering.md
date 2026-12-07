# 0027. Compile Typst posts on the server into sanitized semantic HTML and typst.ts vector artifacts

Status: Accepted. Supersedes the SVG-then-vector output roadmap in
[0008](0008-rendering.md); its separate restricted worker process and cache-key
rules stand.

## Context

[0008](0008-rendering.md) isolated untrusted Typst compilation inside
`motet-render-worker`, starting with static per-page SVG and planning a switch
to `typst.ts` (`reflexo-typst`) vector artifacts drawn in the browser.

Fixed-page SVG or vector drawings alone fit poorly for ordinary play-by-forum
prose: readers expect immediate server-side rendering (SSR) without waiting for
WebAssembly, natural line reflow at any viewport width, native text selection
and find-in-page, World theme CSS custom properties, and accessible DOM
semantics for screen readers. At the same time, handouts, character sheets and
page-like layouts benefit from `typst.ts` responsive vector artifacts.

Separately, `motet-render-worker` originally read all of `stdin` and parsed the
JSON job before applying OS `rlimit`s, leaving job deserialization outside the
declared resource boundary.

## Decision

Compile every post version on the server inside `motet-render-worker`. Never
accept precompiled render artifacts from user records or external services, and
never require client-side Typst compilation to read a post. Support two
complementary server-compiled outputs cached under `RenderKey`:

- **Server-rendered semantic HTML with inline SVG frames:** Evaluate
  [`shiroa`](https://github.com/Myriad-Dreamin/shiroa) and Typst 0.15's
  `typst-html` export for document structure, emitting inline SVG frames for
  math, diagrams and paged blocks. Pass all generated markup through a strict
  element, attribute, CSS and URL-scheme allowlist before caching or serving.
  Use this output as the primary SSR representation for ordinary prose posts —
  providing native reflow, World theme CSS variables and screen-reader
  accessibility — and as the universal fallback for every post.
- **`typst.ts` (`reflexo-typst`) preprocessed vector artifacts:** Compile
  responsive vector artifacts in `motet-render-worker` where rich page-like or
  multi-target rendering is wanted in the browser, drawn under a strict Content
  Security Policy and link-scheme allowlist. Always pair vector artifacts with
  the server-rendered semantic HTML/SVG fallback so no-JS readers, screen
  readers and independent clients can read the post.

Keep optional in-browser `typst.ts` compilation strictly for live composer
preview, pinned to the worker's exact Typst version.

In `motet-render-worker`, apply hard-ceiling OS `rlimit`s and a bounded `stdin`
byte cap *before* reading `stdin` or parsing the JSON `Job`, then tighten
`rlimit`s to the job's requested limits (clamped to the ceiling) before
compiling.

## Consequences

Ordinary prose posts render on first paint as accessible semantic HTML styled
by `@motet/design` tokens, while complex layouts still get `typst.ts` vector
rendering without stranding screen-reader or no-JS users.

`RenderKey` must bind the post CID, Typst/`reflexo-typst`/HTML pipeline
versions, allowlist policy version and layout variants together so upgrades
re-render cleanly from source.

Today `crates/render` enforces ceiling `rlimit`s and bounded `stdin` before job
parsing and emits static per-page SVG; sanitized `shiroa`/`typst-html` output
and `reflexo-typst` vector artifacts remain to be wired into `crates/render`
and the AppView.
