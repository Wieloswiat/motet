import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vitest/config';
import { playwright } from '@vitest/browser-playwright';
import adapter from '@sveltejs/adapter-node';
import { sveltekit } from '@sveltejs/kit/vite';

// The dev shell points this at a Chromium from nixpkgs, so the tests don't
// depend on `playwright install` matching the npm package's browser build.
const chromium = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined;

export default defineConfig(({ command }) => ({
	// Pre-bundle late imports so Vite does not reload running browser tests.
	optimizeDeps: {
		include: [
			'@ark-ui/svelte/dialog',
			'@ark-ui/svelte/menu',
			'@ark-ui/svelte/popover',
			'@ark-ui/svelte/segment-group',
			'multiformats/bases/base64'
		]
	},
	server: {
		allowedHosts: ['motet.test'],
		fs: { allow: [fileURLToPath(new URL('../../packages/design/src/fonts', import.meta.url))] }
	},
	preview: { allowedHosts: ['motet.test'] },
	// Ship adapter-node output without a separate node_modules tree.
	ssr: command === 'build' ? { noExternal: [/.*/] } : undefined,
	plugins: [
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			adapter: adapter(),
			// Posts are rendered by Typst on the server and arrive as SVG; nothing
			// a player writes ever runs as script. The policy keeps it that way.
			csp: {
				mode: 'auto',
				directives: {
					'default-src': ['self'],
					'script-src': ['self'],
					'style-src': ['self', 'unsafe-inline'],
					'img-src': ['self', 'data:', 'blob:', 'https:'],
					'font-src': ['self'],
					'connect-src': ['self'],
					'object-src': ['none'],
					'base-uri': ['self'],
					'form-action': ['self'],
					'frame-ancestors': ['none']
				}
			}
		})
	],
	test: {
		expect: { requireAssertions: true },
		projects: [
			{
				extends: './vite.config.ts',
				test: {
					name: 'client',
					sequence: { groupOrder: 2 },
					setupFiles: ['./test/stryker-browser.ts'],
					provide: {
						strykerActiveMutant: process.env.__STRYKER_ACTIVE_MUTANT__ ?? ''
					},
					browser: {
						enabled: true,
						// Browser projects schedule contexts separately from Vitest’s worker pool.
						fileParallelism: false,
						provider: playwright({ launchOptions: { executablePath: chromium } }),
						instances: [{ browser: 'chromium', headless: true }],
						ui: false
					},
					include: ['src/**/*.svelte.{test,spec}.{js,ts}'],
					exclude: ['src/lib/server/**']
				}
			},

			{
				extends: './vite.config.ts',
				test: {
					name: 'server',
					// Run full-cost key derivations before Chromium starts competing for CPU.
					maxWorkers: 1,
					sequence: { groupOrder: 1 },
					environment: 'node',
					include: ['src/**/*.{test,spec}.{js,ts}'],
					exclude: ['src/**/*.svelte.{test,spec}.{js,ts}']
				}
			}
		]
	}
}));
