export default {
	// Stryker 10.1.1 applies Svelte ranges inside each script, before adding
	// the script's file offset. Local lines 5-10 cover the bindable selection
	// and change handler; Panda's static styles start at local line 12.
	mutate: ['src/lib/components/ThemeSwitch.svelte:5-10'],
	testRunner: 'command',
	coverageAnalysis: 'off',
	commandRunner: { command: '../../node_modules/.bin/vitest run --project client --bail 1' },
	buildCommand: 'node test/stryker-prepare.mjs',
	concurrency: 1,
	symlinkNodeModules: false,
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
	htmlReporter: { fileName: 'reports/mutation/browser/index.html' },
	jsonReporter: { fileName: 'reports/mutation/browser/mutation.json' },
	thresholds: { high: 100, low: 100, break: 100 }
};
