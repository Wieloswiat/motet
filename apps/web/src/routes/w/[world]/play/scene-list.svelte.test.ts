import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import '../../../../app.css';
import Play from './+page.svelte';
import { setPlace } from './reading.js';

const alice = { did: 'did:web:alice.example', handle: 'alice.example' };
const bob = { did: 'did:web:bob.example', handle: 'bob.example' };
const port = { id: '3k6kycarnmw2x', name: 'Port' };
const arc = { id: '3k6kycarnmw2y', name: 'The war', archived: true };
const world = { did: 'did:web:world.example', config: { locations: [port], arcs: [arc] } };
const path = `/w/${encodeURIComponent(world.did)}/play`;

function scene(
	key: string,
	title: string,
	cast: string[],
	state: string,
	location?: string,
	arc?: string
) {
	return {
		uri: `at://${world.did}/at.motet.pilot.scene/${key}`,
		cid: `cid-${key}`,
		value: { $type: 'at.motet.pilot.scene', title, state, cast, openedBy: cast[0], location, arc }
	};
}

const scenes = [
	scene('one', 'Lanterns', [bob.did, alice.did], 'open', port.id),
	scene('two', 'Letters', [bob.did], 'closed', port.id, arc.id),
	scene('three', 'The hill', [bob.did], 'open', 'older-location', arc.id),
	scene('four', 'Before dawn', [alice.did], 'closed')
];

const data = {
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false,
	world,
	session: alice,
	returnTo: path,
	listing: { scenes, cursor: 'next:key' }
};

const props = { params: { world: world.did }, form: null };

afterEach(() => {
	localStorage.clear();
	vi.unstubAllGlobals();
});

// Grouping only by known IDs would drop older scenes. Cast membership need not mean opening a scene.
it('keeps unplaced scenes readable, filters by cast and resumes only this account’s saved World places', async () => {
	await page.viewport(1280, 900);
	vi.stubGlobal('fetch', async () => Response.json([]));
	setPlace(alice.did, world.did, 'two', { epoch: 5, seq: 44 });
	setPlace(alice.did, 'did:web:other.example', 'one', { epoch: 2, seq: 5 });
	const board = await render(Play, { ...props, data });
	const other = board.getByRole('region', { name: 'Other scenes' });
	await expect
		.element(other.getByRole('link', { name: 'The hill open', exact: true }))
		.toBeVisible();
	await expect.element(other.getByRole('link', { name: 'Before dawn closed' })).toBeVisible();
	await board.getByRole('button', { name: /Yours.*2/ }).click();
	const first = board.getByRole('link', { name: 'Lanterns open', exact: true });
	await expect.element(first).toHaveAttribute('href', `${path}/one`);
	await expect.element(board.getByRole('link', { name: /Letters/ })).not.toBeInTheDocument();
	await board.getByRole('button', { name: /Port.*1/ }).click();
	await expect.element(board.getByRole('link', { name: /Before dawn/ })).not.toBeInTheDocument();
	await board.getByRole('button', { name: /Saved.*1/ }).click();
	await expect.element(first).not.toBeInTheDocument();
	await expect
		.element(board.getByRole('link', { name: /Letters.*Resume at place 45/ }))
		.toHaveAttribute('href', `${path}/two?from=5:44`);
	await board.rerender({ data: { ...data, session: bob } });
	await expect.element(board.getByRole('button', { name: /Saved.*0/ })).toBeVisible();
	await expect.element(board.getByRole('link', { name: /Resume/ })).not.toBeInTheDocument();
});

// Dropping the cursor or the archive filter on an empty page strands older results.
it('intersects phone filters, preserving archived assignments for paging but not for new scenes', async () => {
	await page.viewport(390, 844);
	vi.stubGlobal('fetch', async () => Response.json([]));

	const board = await render(Play, {
		...props,
		data: { ...data, returnTo: `${path}?status=closed` }
	});

	await expect.element(board.getByRole('link', { name: /Lanterns/ })).not.toBeInTheDocument();
	await board.getByRole('combobox', { name: 'Locations' }).selectOptions(port.id);
	await board.getByRole('combobox', { name: 'Arcs' }).selectOptions(arc.id);
	await expect.element(board.getByRole('link', { name: 'Letters closed' })).toBeVisible();
	await expect
		.element(board.getByRole('link', { name: 'Open scene' }))
		.toHaveAttribute('href', `${path}/new?location=${port.id}`);
	await board.getByRole('button', { name: /Yours/ }).click();
	await expect.element(board.getByText('No matching scenes on this page.')).toBeVisible();
	const more = board.getByRole('link', { name: 'More scenes' }).element();
	const href = new URL(more.getAttribute('href') ?? '', location.origin);
	expect(href.pathname).toBe(path);
	expect(Object.fromEntries(href.searchParams)).toEqual({
		location: port.id,
		arc: arc.id,
		status: 'yours',
		cursor: 'next:key'
	});
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
});
