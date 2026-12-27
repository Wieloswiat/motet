# Theme Creator, exported

The Theme Creator edits a World's theme record and previews it on sample
screens. It was designed outside this repository and exported as a static
site. This app serves that export through Vite, with the engine, demo
content and styles taken from `@motet/design` instead of the export's copies.
Run `theme-creator` for the standalone editor. It keeps a browser draft.
World settings embeds `index.html?motet=world`. Apply returns edits to the
settings form. Only the form can save a theme to a World.

## Source

- `Motet Theme Creator.zip`, 2,080,366 bytes, SHA-256
  `f9e60c23d5c4d725dcc810bab66fd3315c0cf5dde57bee2e4f879dbd73dc3046`.
- Copied on 2026-10-25.

## What came from where

| Here                       | In the export                                |
| -------------------------- | -------------------------------------------- |
| `index.html`, `frame.html` | the same files, without their inline scripts |
| `src/main.js`              | `index.html`'s inline script                 |
| `src/frame.js`             | `frame.html`'s inline script                 |

The export's `motet/bundle.js`, `motet/worlds.js` and `motet/tokens.css` are
older copies of the files in `@motet/design` (packages/design/UPSTREAM.md);
the editor runs on the newer engine unchanged. Its `motet/bundle.css` is
rebuilt here from the design system's Panda preset.

## Left out

- `motet/fonts/`: the editor uses the shared design package’s licensed Material
  Symbols and text faces instead.
- `motet/mglawica-bg.jpg`: the Mgławica Mocy forum's own art, not ours to
  publish.

## Local changes

- The pages load `/src/styles.css` and one module script each, in place of
  the export's `<link>` and `<script>` tags.
- `src/main.js` and `src/frame.js` start with an import of `src/motet.js`,
  which loads the engine and the demo in the export's order. The rest of each
  file is the inline script, with these local fixes:
  - `index.html`: moves `<title>`, `<meta>`, `<link>`, and `<style>` inside
    `<head>`, adds `lang="en"`, `charset="utf-8"`, a skip link, `<main>`, and `<h1>`,
    and removes the hardcoded white background inline style.
  - `src/main.js`: adds a Blob `<a download>` fallback for the Export Download
    button when `window.claude` is absent, sets `aria-label` on toolbar buttons
    whose text hides at `<= 520px`, adds `tabindex="0"` to swatch chips, revokes
    replaced local art ObjectURLs, fixes the `measureArt()` undo snapshot race,
    adds `Plain display text` and `Spaced paragraphs` toggles to the Reader
    simulation popover and listens to `prefers-contrast: more`. In standalone
    mode, `Cmd/Ctrl+S` writes the local draft immediately and reports whether
    the browser saved it. Save and Apply validate the focused colour field
    even when the browser does not move focus first.
- `vite.config.ts` uses relative URLs so the built pages work in a subdirectory.
- `index.html` and `src/main.js` wait to load the preview until the listener
  is ready. `src/frame.js` releases old theme subscriptions when switching views.
  Both pages use same-origin messages to a specific window.
- `src/world.js` connects an embedded editor to a single World settings
  dialog. The parent sends a new ID with the initial engine record. The
  editor reports whether the theme changed. Apply returns the edited record.
  When a private tab is hidden, the parent can also keep an in-memory copy
  until the owner’s access is checked again. It does not apply the edits.
  `src/world.test.js` checks isolation and error handling.
- In this mode `src/main.js` skips drafts, shared storage, image selection and
  external capabilities. Export omits the World title. Import keeps the title
  and checks colours and ornament limits before replacing the draft.
  The editor and web app share `@motet/design/world-path` for SVG path
  checks. Controls show the compiler’s defaults for omitted fields, not
  values from the Motet preset.
  `src/frame.js` labels sample scenes and omits the demo draft composer.
- Most field descriptions are gone, and choices that had one are plain
  segmented controls. What remains reports a limit or a changed colour.
  Starting themes use the engine's preset names in both modes. An embedded
  editor omits the Imagery section, since a World theme has no art.
