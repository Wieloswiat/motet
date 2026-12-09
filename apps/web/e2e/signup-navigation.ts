import { errors, test, type Page, type Response } from '@playwright/test';

const networkFailures = new Map([
	['ERR_NAME_NOT_RESOLVED', 'dns'],
	['ERR_DNS_TIMED_OUT', 'dns'],
	['ERR_CERT_AUTHORITY_INVALID', 'tls-trust'],
	['ERR_CERT_COMMON_NAME_INVALID', 'tls-name'],
	['ERR_CERT_DATE_INVALID', 'tls-date'],
	['ERR_SSL_PROTOCOL_ERROR', 'tls-protocol'],
	['ERR_CONNECTION_REFUSED', 'connection-refused'],
	['ERR_CONNECTION_RESET', 'connection-reset'],
	['ERR_CONNECTION_CLOSED', 'connection-closed'],
	['ERR_TIMED_OUT', 'timeout'],
	['ERR_CONNECTION_TIMED_OUT', 'timeout'],
	['ERR_INCOMPLETE_CHUNKED_ENCODING', 'partial-response'],
	['ERR_ABORTED', 'aborted']
]);

export function signupNavigationFailure(error: Error): string {
	if (error instanceof errors.TimeoutError) return 'timeout';

	const code = /\bnet::(ERR_[A-Z_]+)\b/.exec(error.message)?.[1];

	return (code && networkFailures.get(code)) || 'other';
}

export async function openSignupDocument(page: Page, app: string): Promise<void> {
	const annotations = test.info().annotations;
	const endpoint = `${app}/sign-in`;
	const started = performance.now();
	const elapsedMs = () => Math.round(performance.now() - started);

	const observe = (response: Response) => {
		if (response.url() !== endpoint || !response.request().isNavigationRequest()) return;

		if (response.request().frame() === page.mainFrame()) {
			annotations.push({
				type: 'members-wire',
				description: `Sign-in document headers: HTTP ${response.status()} (${elapsedMs()}ms)`
			});
		}
	};

	page.on('response', observe);
	let response: Response | null;

	try {
		response = await page.goto('/sign-in');
	} catch (error) {
		const failure = error instanceof Error ? signupNavigationFailure(error) : 'other';
		annotations.push({
			type: 'members-wire',
			description: `Sign-in navigation failed: ${failure} (${elapsedMs()}ms)`
		});
		throw error;
	} finally {
		page.off('response', observe);
	}

	if (response?.url() !== endpoint || response.status() !== 200) {
		annotations.push({
			type: 'members-wire',
			description: 'Sign-in document did not return HTTP 200 at the local entry.'
		});
		throw new Error('Expected HTTP 200 for the sign-in document.');
	}
}
