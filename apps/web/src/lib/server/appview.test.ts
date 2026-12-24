import { afterEach, expect, it, vi } from 'vitest';
import { query } from '#lib/api.js';
import { serverQuery } from './appview.js';

const origin = 'https://motet.example';
const cookie = '__Host-motet_session=revoked.saved';
const page = new Request(`${origin}/`, { headers: { cookie } });

function capture(status: number) {
	const requests: Request[] = [];
	vi.stubEnv('MOTET_APPVIEW_PUBLIC_ORIGIN', origin);
	vi.stubGlobal('fetch', async (input: string | URL, init: RequestInit) => {
		requests.push(new Request(new URL(input, origin), init));

		return Response.json({}, { status });
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllEnvs();
	vi.unstubAllGlobals();
});

// Even a guest can have a revoked session marker. Sending it on first paint or
// on a later scene page makes the AppView refuse an otherwise public request.
it('keeps public discovery and reading independent of saved accounts', async () => {
	const requests = capture(200);
	await serverQuery(page, 'at.motet.pilot.searchWorlds');
	await serverQuery(page, 'at.motet.pilot.getWorld', { actor: 'north.example' });
	await query(fetch, 'at.motet.pilot.getScene', {
		actor: 'north.example',
		scene: 'winter',
		cursor: '0:100'
	});

	expect(requests).toHaveLength(3);

	for (const request of requests) {
		expect(request.headers.has('cookie')).toBe(false);
		expect(request.credentials).toBe('omit');
		expect(request.cache).toBe('no-store');
	}
});

// A broad rule for World or scene methods would silently lose account controls.
it.each(['auth.getSession', 'listMyWorlds', 'getSceneControls'])(
	'keeps the active session on %s and never retries a refusal anonymously',
	async (method) => {
		const requests = capture(401);
		await expect(serverQuery(page, `at.motet.pilot.${method}`)).rejects.toMatchObject({
			status: 401
		});
		expect(requests.map((request) => request.headers.get('cookie'))).toEqual([cookie]);
	}
);
