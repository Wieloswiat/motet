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

- **Exported webfonts.** The `fonts/*.woff2` files in the Theme Creator export
  are not copied. Use system fallbacks until each text or dice font's licence
  is confirmed (ADR 0009). The Material Symbols below come from Google,
  not from the export.
- **`mglawica-bg.jpg`.** The Mgławica Mocy forum's own header art, included
  in the export only to review the sample with the art's author. It is not
  ours to publish.

## Material Symbols

The three `src/fonts/MaterialSymbols*-Subset.woff2` files come from Google's
[Material Symbols variable fonts](https://github.com/google/material-design-icons/tree/10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7/variablefont)
(version 2.978). Google licenses them under Apache 2.0. The source font name
records identify Google LLC as the copyright holder. See
[`src/fonts/LICENSE.txt`](src/fonts/LICENSE.txt) for attribution, the changes
made to the fonts, and the full license.

The subsets retain the ligatures in
[`src/panda/material-symbols-subset.txt`](src/panda/material-symbols-subset.txt),
including names chosen by component state and demo data. The four axes are
unchanged: `FILL` 0–1, `GRAD` −50–200, `opsz` 20–48, `wght` 100–700.
Together the subsets are about 427 KiB, compared with about 12.3 MiB for all
three upstream WOFF2 files.

To regenerate, update the list of ligature names and run from the repository
root. This keeps both the letters used to spell each ligature and the output
glyph for its codepoint. Without `--no-layout-closure`, FontTools would keep
unrelated ligatures made from the same letters.

```sh
set -eu
revision=10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7
source="https://raw.githubusercontent.com/google/material-design-icons/$revision/variablefont"
icons=packages/design/src/panda/material-symbols-subset.txt
out=packages/design/src/fonts
work=$(mktemp -d)
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install fonttools==4.63.0 Brotli==1.2.0

for style in Outlined Rounded Sharp; do
  font="MaterialSymbols${style}"
  upstream="$source/$font%5BFILL%2CGRAD%2Copsz%2Cwght%5D"
  curl -fsSL "$upstream.woff2" -o "$work/$font.woff2"
  curl -fsSL "$upstream.codepoints" -o "$work/$font.codepoints"
  awk '
    NR == FNR { names[$1] = 1; next }
    $1 in names { print "U+" $2; delete names[$1] }
    END { for (name in names) { print "Unknown ligature: " name > "/dev/stderr"; missing = 1 } exit missing }
  ' "$icons" "$work/$font.codepoints" > "$work/unicodes"
  "$work/venv/bin/pyftsubset" "$work/$font.woff2" --flavor=woff2 \
    --no-layout-closure '--layout-features=*' '--name-IDs=*' \
    --text-file="$icons" --unicodes-file="$work/unicodes" \
    --output-file="$out/$font-Subset.woff2"
done
```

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
