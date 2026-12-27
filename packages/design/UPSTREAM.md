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

- **Exported webfonts.** We obtain the text and icon fonts from the sources
  below, not from either design export.
- **`mglawica-bg.jpg`.** The Mgławica Mocy forum's own header art, included
  in the export only to review the sample with the art's author. It is not
  ours to publish.

## Text fonts

The WOFF2 text files in `src/fonts/` are unmodified Latin and Latin Extended
subsets from [Fontsource](https://fontsource.org/), not from the design
export. Each family uses the SIL Open Font License 1.1. See
[`src/fonts/OFL.txt`](src/fonts/OFL.txt) for the copyright notices and terms.
The notices include the upstream [Google Fonts](https://github.com/google/fonts/tree/main/ofl)
`OFL.txt` entries and [Adobe’s Source Serif notice](https://github.com/adobe-fonts/source-serif/blob/release/LICENSE.md).

| Family                | Fontsource package                                                                                                                                          | Font version | Styles                       |
| --------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------ | ---------------------------- |
| IBM Plex Sans         | [@fontsource-variable/ibm-plex-sans@5.3.1](https://registry.npmjs.org/@fontsource-variable/ibm-plex-sans/-/ibm-plex-sans-5.3.1.tgz)                         | v23          | standard-normal, wght-italic |
| IBM Plex Mono         | [@fontsource/ibm-plex-mono@5.3.2](https://registry.npmjs.org/@fontsource/ibm-plex-mono/-/ibm-plex-mono-5.3.2.tgz)                                           | v23          | 400-normal, 500-normal       |
| Source Serif 4        | [@fontsource-variable/source-serif-4@5.3.2](https://registry.npmjs.org/@fontsource-variable/source-serif-4/-/source-serif-4-5.3.2.tgz)                      | v15          | wght-normal, wght-italic     |
| Oxanium               | [@fontsource-variable/oxanium@5.3.1](https://registry.npmjs.org/@fontsource-variable/oxanium/-/oxanium-5.3.1.tgz)                                           | v21          | wght-normal                  |
| Big Shoulders Stencil | [@fontsource-variable/big-shoulders-stencil@5.3.1](https://registry.npmjs.org/@fontsource-variable/big-shoulders-stencil/-/big-shoulders-stencil-5.3.1.tgz) | v4           | wght-normal                  |
| Cormorant Garamond    | [@fontsource-variable/cormorant-garamond@5.3.1](https://registry.npmjs.org/@fontsource-variable/cormorant-garamond/-/cormorant-garamond-5.3.1.tgz)          | v21          | wght-normal                  |
| Grenze Gotisch        | [@fontsource-variable/grenze-gotisch@5.3.1](https://registry.npmjs.org/@fontsource-variable/grenze-gotisch/-/grenze-gotisch-5.3.1.tgz)                      | v20          | wght-normal                  |
| Archivo               | [@fontsource-variable/archivo@5.3.1](https://registry.npmjs.org/@fontsource-variable/archivo/-/archivo-5.3.1.tgz)                                           | v25          | standard-normal              |

To verify the files, fetch each linked archive. Check its SHA-512 against
the registry integrity value below, then compare each WOFF2 file byte for
byte with `package/files/` under the same name. The package’s `metadata.json`
and `LICENSE` give the family, version and licence.

```text
ibm-plex-sans sha512-q1+RXYULMId4Bi579nef8g5v1frmpfniMguOQrVzENha/xDrXlwP2WNl6hkZuNm0lLfHKHIaxVpZX85TKnaoyw==
ibm-plex-mono sha512-FTiS2Eikv25AeMo5qslJhEAV4VWzREQE37VzgXCd3ekccNCGaegEhJdj+rPTvAIxNbshImF1GzOcLFQR9d6T/w==
source-serif-4 sha512-Ln8jJcT7PsLnzDs2t3VdebJxi6VLGaRdHSpeuKq5rAj3i4hBLloJtC66t087eMi3SolETmmXKEh8XsmdmLopAg==
oxanium sha512-SyJ4EXDtrR7OMATBOm+mge+P7LfMsm5+99b7kL3KITOmtBtUUJ9x3ResUoDnpdHcvjSdsTPvIYRPzTuF5zMKsQ==
big-shoulders-stencil sha512-2KRb8t6C7ODpsUGpPUoXCcukJ5rtVVBLqCfXTgp0JCyli7ftbt3eJjeYV4ERtemzPG0FUUs68VCRFL7vU1qyKw==
cormorant-garamond sha512-mcwrbdrss8zp9pRnunmOWJfzKG5ePN2HCkpe+TWYXT5vGx036wfUskaZn/DNQbqzU/9JLWC2J/3xNSsZNGUFeQ==
grenze-gotisch sha512-M+HCCjtS06RgJLUYkGDww11ugmLEvAMF5NG8YYkGMO9NQMBmwULd1AiDhbkRI/q/d6qFhowFbot04U8yY7cGNw==
archivo sha512-kslyKExv7f1/M2puYDcNKh7cqWIBkkjKguP4cX2luuXuAW4Ogzz9DFvm6g8p92sozdTBUaxum0KNyrLvZt+DYg==
```

`src/fonts.css` uses the package Unicode ranges. The browser requests only
the subsets and styles it uses. We keep the width axis (`standard`) for the
condensed IBM Plex Sans and Archivo titles. Reading text has real italic
faces. Other scripts still use system fallbacks.

## Dice font

`src/fonts/dicefont.woff2` draws the die faces. It is the unmodified
`dist/dicefont/dicefont.woff2` from
[DiceFont](https://github.com/fponticelli/dicefont/tree/8f84f12832953f1e8604e93decc168bab29dcfb9)
0.8.0 by Franco Ponticelli, SHA-256
`9e9b7c42f52c1b648cadfeabf6b21610c277006f4c506b9283ee14ead5a27efa`.
Its [licence page](https://github.com/fponticelli/dicefont/blob/8f84f12832953f1e8604e93decc168bab29dcfb9/assets/pages/04.license.md),
README and `package.json` put the font files under the SIL Open Font License
1.1. `src/fonts/OFL.txt` includes its notice.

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
  - Exposes the compiler, palette checks and presets as ES module exports
    instead of assigning `module.exports`, so SvelteKit can import them on
    the server. Browser imports still install `window.Motet` before the
    Theme Creator loads its demo records.
  - Exposes `dieGlyph` as an ES module export so the live reader and the
    design preview use the same DiceFont faces.
  - Applies authored ground/surface overrides before solving foregrounds (clamping
    grounds for readable headroom), re-verifies `on-accent` contrast against 8-bit
    quantized hex after boundary clamping and `accent` overrides, solves `status-ink`
    against `status-soft`, includes `surface-overlay` in `grounds`, and checks high
    contrast targets in `audit()`.
  - Limits generated surface depth in high contrast when even black or white
    text would miss the 15:1 target.
  - Checks an authored `on-accent` label against the final accent fill even when the
    author left the fill unchanged. The fill determines whether to lighten or darken
    the label, not the page mode or the order of the overrides.
  - Solves `chromePalette()` opacity and muted/accent colours across `chrome-ink`,
    `chrome-ink-muted` (including `--chrome-hover`), and `chrome-accent`.
  - Adds optional reader overrides (`plainDisplay`, `paragraphs`, `hideCounts`, `focus`)
    and subtle dark-mode daytime art dimming (`--art-dark-dim`), respects
    `prefers-contrast: more` and `prefers-reduced-transparency: reduce`, listens to live
    OS media changes in `mountWorld()`, and returns `destroy()` to disconnect observers.
  - `ColorPicker` clears an invalid hex entry when another control replaces it.
    Refreshing contrast checks preserves the text and any error. Valid short
    hex colours update the preview without interrupting six-digit input.
  - Names the starting themes by genre (Fantasy, Gothic, Wasteland and so on) instead of
    after the sample Worlds. Their keys are stored in World records and stay the same.
  - Upgrades `enhance()` tooltips to top-layer `popover="manual"`, WCAG 1.4.13 hover
    persistence, viewport clamping, and deduplicated `#m-tip` / Escape listeners.
- `src/tokens.css`: syncs fixed chrome alpha/muted/accent and `contrast-dark`
  `status-ink` colours, adds `color-scheme` to high-contrast themes, and adds
  `@media (prefers-contrast: more)` and `@media (pointer: coarse)` defaults.
  Reader font and density overrides apply before World hydration. The
  `data-contrast="high"` rule pairs high-contrast tokens with `light-dark()`
  so choosing more contrast need not pin a light or dark theme.
- `src/panda/recipes/patterns.ts`: log posts keep the foreground paired with
  a name plate. Only plain names use the log accent.
- `src/panda/global.ts`: uses `on-accent-soft` for selected text. The selection
  uses the soft accent fill, which can have too little contrast with page ink.
- `src/panda/` (`global.ts`, `tokens.ts`, `recipes/*`): adds OS dark-mode defaults,
  `.m-skip-link`, reader hooks (`[data-hide-counts=on]`, `[data-focus=on]`), `forced-colors`
  focus/switch/slider rules, `[data-reduce-motion]` / reduced-transparency parity, 44px
  coarse-pointer touch targets, top-layer `.m-tooltip`, fluid scene title clamp,
  safe-area insets on `.m-world__page`, and dark-mode art dimming filter.
