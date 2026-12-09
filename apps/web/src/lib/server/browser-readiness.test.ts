import { errors } from '@playwright/test';
import { describe, expect, it } from 'vitest';
import { assertSignInDocument, safePreviewFailure } from '../../../e2e/preview-ready.js';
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
