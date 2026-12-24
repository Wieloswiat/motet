import { mkdir, rename, rm } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';

const web = new URL('../web/', import.meta.url);
const output = new URL('creator/dist/', web);
const assets = new URL('static/theme-creator/', web);

// Keep the HTML in the server bundle so its response sets the editor-only frame policy.
// A separate output directory lets pnpm build the standalone editor in parallel.
await build({ build: { outDir: fileURLToPath(output), emptyOutDir: true } });

await rm(assets, { recursive: true, force: true });

await mkdir(assets, { recursive: true });

await rename(new URL('assets', output), new URL('assets', assets));
