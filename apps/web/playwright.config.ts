import { defineConfig } from '@playwright/test';

// See vite.config.ts: the dev shell provides Chromium.
const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined;

const baseURL = 'https://motet.test';
const previewURL = 'http://127.0.0.1:4174';

export default defineConfig({
	webServer: {
		command: 'pnpm build && pnpm preview --host 127.0.0.1 --port 4174 --strictPort',
		url: previewURL,
		timeout: 180_000,
		reuseExistingServer: false
	},
	globalSetup: './e2e/preview-ready.ts',
	testDir: 'e2e',
	testMatch: '**/*.e2e.ts',
	// The HTML report includes filled values even on success. A failure's
	// error-context.md can contain a snapshot even when tracing is off.
	reporter: [['./e2e/journey-reporter.ts']],
	preserveOutput: 'never',
	use: {
		baseURL,
		colorScheme: 'light',
		trace: 'off',
		screenshot: 'off',
		video: 'off',
		launchOptions: { executablePath }
	}
});
