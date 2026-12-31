import { mkdir, stat } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import type { FullConfig } from '@playwright/test';

const prefix = 'Motet preview readiness: ';

const unsafeReport =
	'Use the configured reporter without recording overrides, or tests-members-play for private play.';

const unsafeScratch = 'The Playwright output directory must be private.';

const inaccessible =
	'cannot read the public HTTPS sign-in document. Check local DNS, CA trust and proxy routing.';

const wrongType = 'sign-in document was not HTML.';
const wrongPage = 'sign-in document did not contain the Motet signup form.';

export function safePreviewFailure(message?: string): string | undefined {
	const line = message?.replace(/^Error: /, '');

	if (!line?.startsWith(prefix)) return undefined;

	const reason = line.slice(prefix.length);

	if (
		[inaccessible, wrongType, wrongPage, unsafeReport, unsafeScratch].includes(reason) ||
		/^sign-in document returned HTTP [1-5][0-9]{2}\.$/.test(reason)
	)
		return line;
}

export async function assertSignInDocument(response: Response): Promise<void> {
	if (response.status !== 200) {
		throw new Error(`${prefix}sign-in document returned HTTP ${response.status}.`);
	}

	if (!response.headers.get('content-type')?.startsWith('text/html')) {
		throw new Error(`${prefix}${wrongType}`);
	}

	const html = await response.text().catch(() => null);

	if (html === null) throw new Error(`${prefix}${inaccessible}`);

	if (
		!/<nav\b[^>]*\baria-label="Motet"/.test(html) ||
		!/<form\b[^>]*\baction="\/oauth\/sign-up"/.test(html)
	) {
		throw new Error(`${prefix}${wrongPage}`);
	}
}

export async function verifySignInPreview(origin: URL): Promise<void> {
	const response = await fetch(new URL('/sign-in', origin), {
		redirect: 'manual',
		signal: AbortSignal.timeout(10_000)
	}).catch(() => null);

	if (response === null) throw new Error(`${prefix}${inaccessible}`);

	await assertSignInDocument(response);
}

// Even a successful sign-up can expose credentials in a second reporter's step titles.
export function checkReporter(reporters: FullConfig['reporter'], members: boolean) {
	const name = members ? 'member-play-reporter.ts' : 'journey-reporter.ts';
	const expected = fileURLToPath(new URL(name, import.meta.url));

	if (reporters.length !== 1 || reporters[0][0] !== expected || process.env.PW_TEST_REPORTER)
		throw new Error(`${prefix}${unsafeReport}`);
}

export default async function verifyPreview(config: FullConfig): Promise<void> {
	checkReporter(
		config.reporter,
		process.env.MOTET_E2E_MEMBERS_PLAY === 'enabled' ||
			process.env.MOTET_E2E_MEMBERS_POST === 'enabled' ||
			process.env.MOTET_TEST_WORLD_CONVERSION === 'true'
	);

	for (const { outputDir, use } of config.projects) {
		if (
			config.preserveOutput !== 'never' ||
			use.trace !== 'off' ||
			use.screenshot !== 'off' ||
			use.video !== 'off'
		)
			throw new Error(`${prefix}${unsafeReport}`);

		// Playwright clears --output before setup and removes each test's files after teardown.
		await mkdir(outputDir, { recursive: true, mode: 0o700 });

		if ((await stat(outputDir)).mode & 0o077) throw new Error(`${prefix}${unsafeScratch}`);
	}

	// The direct Playwright check owns :4174; this checks the independent HTTPS proxy path.
	await verifySignInPreview(new URL('https://motet.test'));
}
