import { render } from 'vitest-browser-svelte';
import { afterEach, expect, it, vi } from 'vitest';
import Home from '../../../+page.svelte';
import Index from './+page.svelte';
import Reader from './[scene]/+page.svelte';
import { readPlaces, setPlace } from './reading.js';

const world = { did: 'did:plc:world', displayName: 'The Marches' };
const alice = { did: 'did:plc:alice', handle: 'alice.example.net' };
const bob = { did: 'did:plc:bob', handle: 'bob.example.net' };

const scene = {
	uri: 'at://did:plc:world/at.motet.pilot.scene/gate',
	cid: 'bafy-scene',
	value: {
		$type: 'at.motet.pilot.scene',
		title: 'The old gate',
		state: 'closed',
		cast: [alice.did],
		openedBy: alice.did
	}
};

function post(seq: number) {
	return {
		admission: { uri: `at://did:plc:world/at.motet.pilot.admission/${seq}`, cid: `a${seq}` },
		uri: `at://did:plc:bob/at.motet.pilot.post/${seq}`,
		cid: `p${seq}`,
		author: bob.did,
		place: { epoch: 4, seq },
		value: {
			$type: 'at.motet.pilot.post',
			register: 'in-character',
			body: `The tide rises ${seq}`,
			createdAt: '2026-01-02T00:00:00Z'
		}
	};
}

const layout = { canManageInvites: false, playerDomain: null, memberPlayEnabled: false };

const homeData = {
	offerSignup: false,
	memberPlayEnabled: false,
	yours: null,
	discover: { worlds: [] }
};

const props = {
	params: { world: world.did, scene: 'gate' },
	form: null,
	data: {
		...layout,
		world,
		session: alice,
		sceneKey: 'gate',
		sceneControls: null,
		sceneControlsUnavailable: false,
		returnTo: '/w/did:plc:world/play/gate',
		scenePage: { world, scene, posts: [post(99)], cursor: '4:99' }
	}
};

const update = { timeout: 1000 };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	localStorage.clear();
});

// Page indices can skip gaps, and persisting the response leaks scene and post text.
it('saves an admitted place beyond page one and resumes it from the index and a live Home title', async () => {
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
		const query = new URL(String(input), location.origin).searchParams;
		const cursor = query.get('cursor');

		if (cursor === '4:99') return Response.json({ world, scene, posts: [post(203)] });

		if (cursor === '4:203' && query.get('limit') === '1') {
			return Response.json({
				world,
				scene: { ...scene, value: { ...scene.value, title: 'The rebuilt gate' } },
				posts: [post(250)]
			});
		}

		return new Response(null, { status: 404 });
	});

	const reader = await render(Reader, props);
	await reader.getByRole('button', { name: 'Load more posts' }).click();
	const later = reader.getByRole('article').filter({ hasText: 'The tide rises 203' });
	await later.getByRole('button', { name: 'Save place' }).click();
	await expect.element(later.getByRole('button', { name: 'Place saved' }), update).toBeVisible();
	const storage = JSON.stringify(localStorage);
	expect(storage).not.toContain('The tide rises');
	expect(storage).not.toContain('The old gate');
	await reader.unmount();

	const path = '/w/did%3Aplc%3Aworld/play/gate?from=4:203';

	const index = await render(Index, {
		params: { world: world.did },
		form: null,
		data: {
			...layout,
			session: alice,
			world,
			listing: { scenes: [scene] },
			returnTo: '/w/did:plc:world/play'
		}
	});

	await expect
		.element(index.getByRole('link', { name: /Resume at place 204/ }), update)
		.toHaveAttribute('href', path);
	await index.unmount();

	const home = await render(Home, { data: { ...homeData, session: alice } });
	await expect
		.element(home.getByRole('link', { name: /The rebuilt gate.*Later posts/ }), update)
		.toHaveAttribute('href', path);
	await home.rerender({ data: { ...homeData, session: bob } });
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
	await home.rerender({ data: { ...homeData, session: alice } });
	await expect.element(home.getByRole('link', { name: /The rebuilt gate/ }), update).toBeVisible();
	await home.rerender({ data: { ...homeData, session: null } });
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
});

// A stale link must not show a removed title or fall back to another scene's labels.
it('allows removal of unavailable scenes without rendering an unverified link', async () => {
	setPlace(alice.did, world.did, 'missing', { epoch: 2, seq: 0 });
	vi.stubGlobal('fetch', async () => Response.json(props.data.scenePage));
	const home = await render(Home, { data: { ...homeData, session: alice } });
	await expect.element(home.getByText('Scene unavailable.'), update).toBeVisible();
	await expect.element(home.getByRole('link', { name: /gate/ }), update).not.toBeInTheDocument();
	await home.getByRole('button', { name: 'Remove' }).click();
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
	expect(readPlaces(alice.did)).toEqual([]);
});

// Optimistically moving the saved marker after a quota failure loses the reader's place.
it('keeps the previous saved place visible when storage fails', async () => {
	setPlace(alice.did, world.did, 'gate', { epoch: 3, seq: 0 });
	const reader = await render(Reader, props);
	vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
		throw new DOMException('Full', 'QuotaExceededError');
	});
	await reader.getByRole('button', { name: 'Save place' }).click();
	await expect.element(reader.getByRole('alert'), update).toBeVisible();
	await expect
		.element(reader.getByRole('link', { name: /Resume at place 1 · epoch 3/ }), update)
		.toBeVisible();
});

// Untrusted keys must not route outside public play; updating must not evict other scenes early.
it('rejects malformed entries and keeps one position per scene in the last six saved', () => {
	const noise = { world: world.did, scene: '..', epoch: 0, seq: 2 };
	localStorage.setItem(
		`motet.publicPlaces.v1:${alice.did}`,
		JSON.stringify([noise, null, { ...noise, scene: 'gate', seq: -1 }])
	);
	expect(readPlaces(alice.did)).toEqual([]);

	for (let i = 0; i < 7; i++) {
		setPlace(alice.did, world.did, `s${i}`, { epoch: 0, seq: i });
	}

	setPlace(alice.did, world.did, 's1', { epoch: 1, seq: 42 });
	expect(readPlaces(alice.did).map((mark) => mark.seq)).toEqual([42, 6, 5, 4, 3, 2]);
});
