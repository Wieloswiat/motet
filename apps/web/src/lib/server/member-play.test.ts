import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { memberPlayStatus } from './member-play.js';

const origin = 'https://motet.example';
const endpoint = `${origin}/xrpc/at.motet.pilot.getMemberSceneContinuation`;
const cookie = '__Host-motet_session=fixture';

function entry(headers: Record<string, string> = {}): Request {
	return new Request('https://untrusted-host.example/play/continue?consent=granted', {
		headers: { cookie, 'x-forwarded-host': 'untrusted-proxy.example', ...headers }
	});
}

function reply(status: number, body: Record<string, string | boolean | null> | null) {
	return vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
		Response.json(body, { status })
	);
}

beforeEach(() => {
	vi.stubEnv('MOTET_APPVIEW_PUBLIC_ORIGIN', origin);
	vi.stubEnv('MOTET_WEB_MEMBERS_PLAY', 'true');
});

afterEach(() => {
	vi.unstubAllEnvs();
	vi.unstubAllGlobals();
});

describe('server-side member play status', () => {
	it('can return from an OAuth navigation without trusting the request Host or forwarding fetch metadata', async () => {
		const upstream = reply(200, { pending: null });
		vi.stubGlobal('fetch', upstream);

		const status = await memberPlayStatus(
			entry({
				'sec-fetch-site': 'cross-site',
				'sec-fetch-mode': 'navigate',
				'sec-fetch-dest': 'document'
			}),
			true
		);

		expect(status.kind).toBe('available');
		expect(upstream).toHaveBeenCalledOnce();
		const call = upstream.mock.calls.at(0);

		if (!call) throw new Error('Pending member status was not requested');

		const request = new Request(...call);
		expect(request.url).toBe(endpoint);
		expect(request.method).toBe('GET');
		expect(request.cache).toBe('no-store');
		expect(request.redirect).toBe('error');
		expect(Object.fromEntries(request.headers)).toEqual({
			accept: 'application/json',
			cookie,
			origin
		});
	});

	it('does not ask for member status when a different origin embeds or fetches the page', async () => {
		const upstream = reply(200, { pending: null });
		vi.stubGlobal('fetch', upstream);

		const blocked: Record<string, string>[] = [
			{ origin: 'https://untrusted-site.example' },
			{ 'sec-fetch-site': 'cross-site', 'sec-fetch-mode': 'navigate', 'sec-fetch-dest': 'iframe' },
			{ 'sec-fetch-site': 'same-site', 'sec-fetch-mode': 'cors' }
		];

		for (const headers of blocked) {
			expect(await memberPlayStatus(entry(headers), true)).toEqual({ kind: 'off' });
		}

		expect(upstream).not.toHaveBeenCalled();
	});

	it.each(['MethodNotImplemented', 'NotSupported'])(
		'treats exact missing or unsupported status %s as off',
		async (error) => {
			vi.stubGlobal('fetch', reply(501, { error }));
			expect(await memberPlayStatus(entry(), true)).toEqual({ kind: 'off' });
		}
	);

	it.each([
		[401, { error: 'AuthRequired' }],
		[503, { error: 'Unavailable' }],
		[501, { error: 'Unexpected' }],
		[200, { available: true }],
		[200, null]
	])(
		'does not turn HTTP %i with body %j into a private affordance or report it switched off',
		async (code, body) => {
			vi.stubGlobal('fetch', reply(code, body));
			expect(await memberPlayStatus(entry(), true)).toEqual({ kind: 'unavailable' });
		}
	);
});
