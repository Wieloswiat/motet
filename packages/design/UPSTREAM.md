# Motet design system, exported

The design system is designed outside this repository, in a claude.ai design
artifact, and copied in here. This record identifies the copied version, so
that the next export can replace these files and keep the local changes.

## Source

- Artifact: "Motet Design", <https://claude.ai/artifact/B5oJDfYzEoAoo6SNQpVcSQ>
  (id `51a6e4a4-bc69-42ce-92f6-d8bb07e9401d`), version `1792936696-7d04`. Its
  last change is dated 2026-10-16 ("View transitions: Motet.transition() …").
- Copied on 2026-10-25 by reading the artifact's published files.

## What came from where

Paths in the artifact are under `project/`.

| Here                                 | In the artifact                        |
| ------------------------------------ | -------------------------------------- |
| `src/panda/` (preset and recipes)    | `panda/`                               |
| `src/engine/motet.js`                | `components/bundle.js`                 |
| `src/engine/motet.d.ts`              | `components/index.d.ts`                |
| `src/demo/worlds.js`                 | `components/demo/worlds.js`            |
| `src/tokens.json`                    | `tokens.json`                          |
| `docs/` (README, 01–11, components/) | the same files                         |
| `src/tokens.css`                     | the Theme Creator's `motet/tokens.css` |

`components/bundle.css` is not copied: `apps/web` and `apps/theme-creator`
build the same CSS from `src/panda/` with Panda.

`src/demo/worlds.d.ts` is ours: the export has no types for the demo.

## Left out

- **Webfonts.** The Theme Creator export ships `fonts/*.woff2`. They are not
  committed until each font's licence is confirmed (ADR 0009). `src/fonts.css` keeps the
  `@font-face` rules for when they are; until then the stacks fall back to
  system fonts and Material Symbols icons show their ligature names.
- **`mglawica-bg.jpg`.** The Mgławica Mocy forum's own header art, included
  in the export only to review the sample with the art's author. It is not
  ours to publish.

## Local changes

Reapply these after a new export:

- `src/panda/recipes/controls.ts`: in the `button` and `iconButton` bases, a
  key written before `...stateLayer` was silently overwritten by the spread
  (TypeScript error TS2783). The pressed radius and the hover ink are now
  merged into the state layer's own `&:active:not(:disabled)` and
  `@media (hover: hover)` entries, so both apply as the export intended.
- `src/engine/motet.d.ts`: declares `defaultRecord` and `presets`, which the
  engine exports but the declarations missed, and types `window.Motet` as the
  module.
- `src/demo/worlds.js`: the Mgławica Mocy World has no art, since the image is
  left out (see above).
- `src/engine/motet.js` and `src/engine/motet.d.ts`:
  - Applies authored ground/surface overrides before solving foregrounds (clamping
    grounds for readable headroom), re-verifies `on-accent` contrast against 8-bit
    quantized hex after boundary clamping and `accent` overrides, solves `status-ink`
    against `status-soft`, includes `surface-overlay` in `grounds`, and checks high
    contrast targets in `audit()`.
  - Solves `chromePalette()` opacity and muted/accent colours across `chrome-ink`,
    `chrome-ink-muted` (including `--chrome-hover`), and `chrome-accent`.
  - Adds optional reader overrides (`plainDisplay`, `paragraphs`, `hideCounts`, `focus`)
    and subtle dark-mode daytime art dimming (`--art-dark-dim`), respects
    `prefers-contrast: more` and `prefers-reduced-transparency: reduce`, listens to live
    OS media changes in `mountWorld()`, and returns `destroy()` to disconnect observers.
  - Upgrades `enhance()` tooltips to top-layer `popover="manual"`, WCAG 1.4.13 hover
    persistence, viewport clamping, and deduplicated `#m-tip` / Escape listeners.
- `src/tokens.css`: syncs fixed chrome alpha/muted/accent and `contrast-dark`
  `status-ink` colours, adds `color-scheme` to high-contrast themes, and adds
  `@media (prefers-contrast: more)` and `@media (pointer: coarse)` defaults.
- `src/panda/` (`global.ts`, `tokens.ts`, `recipes/*`): adds OS dark-mode defaults,
  `.m-skip-link`, reader hooks (`[data-hide-counts=on]`, `[data-focus=on]`), `forced-colors`
  focus/switch/slider rules, `[data-reduce-motion]` / reduced-transparency parity, 44px
  coarse-pointer touch targets, top-layer `.m-tooltip`, fluid scene title clamp,
  safe-area insets on `.m-world__page`, and dark-mode art dimming filter.
