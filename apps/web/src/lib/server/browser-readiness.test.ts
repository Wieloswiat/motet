import { fileURLToPath } from 'node:url';
import { errors } from '@playwright/test';
import { describe, expect, it } from 'vitest';
import { diagnostics } from '../../../e2e/journey-reporter.js';
import {
	assertSignInDocument,
	checkReporter,
	safePreviewFailure
} from '../../../e2e/preview-ready.js';
import { signupNavigationFailure } from '../../../e2e/signup-navigation.js';

const html = { 'content-type': 'text/html; charset=utf-8' };

const signIn =
	'<nav class="site" aria-label="Motet"></nav><form action="/oauth/sign-up" method="POST"></form>';

describe('browser fixture sign-in readiness', () => {
	it('accepts the local app signup form', async () => {
		await expect(
			assertSignInDocument(new Response(signIn, { headers: html }))
		).resolves.toBeUndefined();
	});

	it.each([204, 302, 401, 403, 404, 502])(
		'rejects a wrong upstream response even if reachable (HTTP %i)',
		async (status) => {
			await expect(
				assertSignInDocument(new Response(null, { status, headers: html }))
			).rejects.toThrow(`HTTP ${status}`);
		}
	);

	it('rejects an unrelated HTTP 200 without retaining the document body', async () => {
		await expect(
			assertSignInDocument(new Response('PRIVATE_SENTINEL', { headers: html }))
		).rejects.toThrow(
			/^Motet preview readiness: sign-in document did not contain the Motet signup form\.$/
		);
	});
});

it('retains the sign-in failure category, not private URL or unknown text', () => {
	expect(
		signupNavigationFailure(
			new Error('page.goto: net::ERR_CERT_AUTHORITY_INVALID at PRIVATE_SENTINEL')
		)
	).toBe('tls-trust');
	expect(signupNavigationFailure(new errors.TimeoutError('PRIVATE_SENTINEL'))).toBe('timeout');
	expect(signupNavigationFailure(new Error('page.goto: net::ERR_PRIVATE_SENTINEL'))).toBe('other');
});

it('emits only complete allowlisted readiness messages from the runner', () => {
	const known = 'Motet preview readiness: sign-in document returned HTTP 502.';

	expect(safePreviewFailure(`Error: ${known}`)).toBe(known);
	expect(safePreviewFailure(`Error: ${known} PRIVATE_SENTINEL`)).toBeUndefined();
});

it('a second reporter must not retain every fill, even with the protected reporter first', () => {
	const normal = fileURLToPath(new URL('../../../e2e/journey-reporter.ts', import.meta.url));
	const members = fileURLToPath(new URL('../../../e2e/member-play-reporter.ts', import.meta.url));

	expect(() => checkReporter([[normal]], false)).not.toThrow();
	expect(() => checkReporter([[members]], true)).not.toThrow();
	expect(() => checkReporter([[normal]], true)).toThrow();
	expect(() => checkReporter([[members], ['html']], true)).toThrow();
	expect(() => checkReporter([['list']], false)).toThrow();
});

it('reports where a new account journey failed without copying the failed input or page', () => {
	const location = { file: '/PRIVATE_SENTINEL/new.e2e.ts', line: 3, column: 7 };

	const error = {
		location: { ...location, line: 9 },
		message: 'Fill "PRIVATE_SENTINEL"',
		stack: 'Error: PRIVATE_SENTINEL',
		snippet: 'PRIVATE_SENTINEL'
	};

	const result = {
		status: 'failed' as const,
		duration: 12,
		annotations: [{ type: 'issue', description: 'PRIVATE_SENTINEL' }],
		errors: [error],
		steps: [{ title: 'Fill "PRIVATE_SENTINEL"' }],
		stdout: ['PRIVATE_SENTINEL']
	};

	const test = { title: 'account setup', location };
	const lines = diagnostics(test, result).join('\n');

	expect(lines).toContain('account setup: failed');
	expect(lines).toContain('new.e2e.ts:9:7');
	expect(lines).not.toContain('PRIVATE_SENTINEL');
	expect(diagnostics(test, { ...result, status: 'passed' }).join('\n')).not.toContain(
		'PRIVATE_SENTINEL'
	);
});
