import { afterEach, expect, it, vi } from 'vitest';
import { worldPage } from '../world.server.js';
import { load as play } from './+page.server.js';
import { load as reader } from './[scene]/+page.server.js';

const origin = 'https://motet.example';
const world = { did: 'did:plc:harbour', handle: 'harbour.example' };
const other = { did: 'did:plc:other', handle: world.handle };
const params = { world: world.handle, scene: 'gate' };

function visit(path: string) {
	const url = new URL(`/w/${world.handle}/${path}`, origin);

	return { request: new Request(url), url, params };
}

afterEach(() => {
	vi.unstubAllEnvs();
	vi.unstubAllGlobals();
});

// A bare identity can still resolve after public play ends. It must not turn a
// bookmark into a new polling page, or strand an owner after losing a receipt.
it('stops public reads on an unlisted World while preserving management recovery', async () => {
	vi.stubEnv('MOTET_APPVIEW_PUBLIC_ORIGIN', origin);
	let listed = true;
	vi.stubGlobal('fetch', async ({ pathname, searchParams }: URL) => {
		if (pathname.endsWith('.getWorld')) return Response.json(world);

		if (pathname.endsWith('.getScene')) return new Response(null, { status: 404 });

		if (pathname.endsWith('.searchWorlds')) {
			const worlds = searchParams.get('world') === world.did ? (listed ? [world] : []) : [other];

			return Response.json({ worlds });
		}

		return Response.json({ scenes: [] });
	});
	const bookmark = visit('play/gate?from=2:10');
	await expect(reader(bookmark)).resolves.toMatchObject({ world, scenePage: null });
	listed = false;
	await expect(reader(bookmark)).rejects.toMatchObject({ status: 404 });
	await expect(play(visit('play'))).rejects.toMatchObject({ status: 404 });
	await expect(worldPage(visit('manage'))).resolves.toMatchObject({ world });
});

// Decoding after hydration is too late: the browser already received the raw listing.
it('does not send a new handle owner’s scene list with the previous World’s page', async () => {
	vi.stubEnv('MOTET_APPVIEW_PUBLIC_ORIGIN', origin);
	vi.stubGlobal('fetch', async ({ pathname, searchParams }: URL) => {
		if (pathname.endsWith('.getWorld')) return Response.json({ ...world, displayName: 'Harbour' });
		const owner = searchParams.get('actor') === world.did ? world : other;
		const uri = `at://${owner.did}/at.motet.pilot.scene/pier`;

		return Response.json({ scenes: [{ uri, cid: 'v1', value: { title: owner.did } }] });
	});
	const page = await play(visit('play'));
	expect(page.listing.scenes[0].uri).toBe(`at://${page.world.did}/at.motet.pilot.scene/pier`);
	expect(JSON.stringify(page)).not.toContain(other.did);
});
