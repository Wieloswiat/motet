import { query } from '#lib/api.js';
import { memberSceneStatusMethod, type MemberSceneStatus } from '#lib/member-play/api.js';

/**
 * The web server cannot address the AppView: the origin is missing or is not
 * an HTTPS origin. This is a deployment fault, not an AppView outage, so
 * callers must not degrade to a signed-out page and hide it.
 */
export class AppViewConfigError extends Error {
	constructor(message: string) {
		super(message);
		this.name = 'AppViewConfigError';
	}
}

/**
 * Query the configured AppView. Forward the browser session except for public projections.
 *
 * `timeoutMs` bounds the whole exchange, response body included. An expired
 * timeout reaches the caller as a rejected fetch, the same as a network fault.
 */
export async function serverQuery<Output>(
	request: Request,
	method: string,
	params: Record<string, string | number | boolean | undefined> = {},
	{ timeoutMs }: { timeoutMs?: number } = {}
): Promise<Output> {
	return queryAppView(request, appViewOrigin(), method, params, timeoutMs);
}

/** Read only the pending member choice from the configured AppView. */
export async function serverMemberSceneStatus(
	request: Request
): Promise<MemberSceneStatus | undefined> {
	const origin = appViewOrigin();

	if (!permitsMemberStatus(request, origin.origin)) return undefined;

	return queryAppView(request, origin, memberSceneStatusMethod, {}, 2000, 'memberStatus');
}

/** Only offer signup when the AppView has a valid provider. */
export function signupHost(): string | null {
	const provider = URL.parse(process.env.MOTET_APPVIEW_DEFAULT_PDS ?? '');

	return provider?.protocol === 'https:' &&
		!provider.port &&
		provider.href === `${provider.origin}/`
		? provider.hostname
		: null;
}

function appViewOrigin(): URL {
	const configured = process.env.MOTET_APPVIEW_PUBLIC_ORIGIN;

	if (!configured) {
		throw new AppViewConfigError('MOTET_APPVIEW_PUBLIC_ORIGIN is required by the web server');
	}

	let origin: URL;

	try {
		origin = new URL(configured);
	} catch {
		throw new AppViewConfigError('MOTET_APPVIEW_PUBLIC_ORIGIN must be an HTTPS origin');
	}

	if (
		origin.protocol !== 'https:' ||
		origin.username ||
		origin.password ||
		origin.pathname !== '/' ||
		origin.search ||
		origin.hash
	) {
		throw new AppViewConfigError('MOTET_APPVIEW_PUBLIC_ORIGIN must be an HTTPS origin');
	}

	return origin;
}

function queryAppView<Output>(
	request: Request,
	origin: URL,
	method: string,
	params: Record<string, string | number | boolean | undefined>,
	timeoutMs: number | undefined,
	mode?: 'memberStatus'
): Promise<Output> {
	// Do not derive this destination from the request Host header: it carries
	// the browser's session cookie and must only go to the configured AppView.
	const appviewFetch: typeof fetch = (input, init) => {
		const headers = new Headers(init?.headers);

		if (init?.credentials !== 'omit') {
			const cookie = request.headers.get('cookie');

			if (cookie) headers.set('cookie', cookie);
		}

		if (mode === 'memberStatus') headers.set('origin', origin.origin);

		return globalThis.fetch(new URL(String(input), origin), {
			...init,
			headers,
			cache: 'no-store',
			redirect: mode === 'memberStatus' ? 'error' : init?.redirect,
			signal: timeoutMs === undefined ? undefined : AbortSignal.timeout(timeoutMs)
		});
	};

	return query<Output>(appviewFetch, method, params);
}

function permitsMemberStatus(request: Request, origin: string): boolean {
	const incomingOrigin = request.headers.get('origin');

	if (request.method !== 'GET' || (incomingOrigin !== null && incomingOrigin !== origin))
		return false;

	const site = request.headers.get('sec-fetch-site');

	if (site === null || site === 'same-origin' || site === 'none') return true;

	// OAuth returns by top-level navigation, not by a cross-origin document fetch or iframe.
	return (
		request.headers.get('sec-fetch-mode') === 'navigate' &&
		request.headers.get('sec-fetch-dest') === 'document'
	);
}
