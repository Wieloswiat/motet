const vitestRunner = new URL(
	'../../packages/design/node_modules/@stryker-mutator/vitest-runner/dist/src/index.js',
	import.meta.url
).pathname;

/** @type {import('@stryker-mutator/core').PartialStrykerOptions} */
export default {
	// Bracketed SvelteKit route segments are character classes in Stryker globs;
	// match `[world]` with `*` so `records.ts` is instrumented.
	mutate: [
		'src/lib/plc/repository-key.ts',
		'src/lib/plc/index.ts',
		'src/lib/owner-key/index.ts',
		'src/routes/w/*/play/records.ts',
		'src/routes/world-target.ts'
	],
	testRunner: 'vitest',
	plugins: [vitestRunner],
	vitest: { configFile: 'vitest.stryker.config.ts' },
	coverageAnalysis: 'perTest',
	concurrency: 2,
	ignorePatterns: [
		'build/**',
		'.svelte-kit/**',
		'styled-system/**',
		'reports/**',
		'playwright-report/**',
		'test-results/**',
		'e2e/**'
	],
	reporters: ['clear-text', 'progress', 'html', 'json'],
	htmlReporter: { fileName: 'reports/mutation/index.html' },
	jsonReporter: { fileName: 'reports/mutation/mutation.json' },
	thresholds: { high: 100, low: 100, break: 100 }
};
