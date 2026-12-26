import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import '../../../../app.css';
import Directory from './+page.svelte';

const world = { did: 'did:plc:harbour', joinPolicy: 'invite' };

const data = {
	world,
	session: { did: 'did:plc:alice', handle: 'alice.example.net' },
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false,
	listing: { characters: [] },
	mine: false,
	q: '',
	paged: false,
	returnTo: '/'
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A World can close intake after acceptance. Hiding every action on archive
// would also strand a private draft that its author can still discard.
it('keeps the draft route for a signed-in player when character creation closes', async () => {
	const screen = await render(Directory, { data, params: { world: world.did }, form: null });
	const draft = screen.getByRole('link', { name: /Check application/ });
	const create = screen.getByRole('link', { name: 'New character' });
	await expect.element(draft).toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/apply');
	await expect.element(create).toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/characters/new');
	await expect
		.element(screen.getByRole('link', { name: 'All your public cards' }))
		.toHaveAttribute('href', '/characters?world=did%3Aplc%3Aharbour#published');
	await screen.rerender({ data: { ...data, world: { ...world, config: { archived: true } } } });
	await expect.element(draft).toBeVisible();
	await expect.element(create).not.toBeInTheDocument();
	await screen.rerender({ data: { ...data, session: null } });
	await expect.element(draft).not.toBeInTheDocument();
	await expect.element(create).not.toBeInTheDocument();
});

// Filtering tiles after grouping would leave the blocked player's affiliation on
// screen. Switching to rows must not switch back to the unfiltered directory.
it('filters names and affiliations in both directory views without losing the next page', async () => {
	const rkey = '3jzfcijpj2z2a';

	function entry(name: string, affiliation: string) {
		const author = `did:plc:${name.toLowerCase()}`;

		return {
			author,
			posts: 0,
			sceneCount: 0,
			card: {
				name,
				sheet: { affiliation },
				uri: `at://${author}/at.motet.pilot.character/${rkey}`,
				rkey,
				cid: 'card',
				createdAt: '2026-01-03T08:00:00Z'
			}
		};
	}

	const characters = [entry('Pilot', 'Guild'), entry('Scout', 'Spies'), entry('Shark', 'Reef')];

	const settings = {
		revision: '1',
		words: ['reef'],
		blocked: [characters[1].author],
		content: 'show',
		spoilers: 'hide'
	};

	let muted: string[] = [];
	vi.stubGlobal('fetch', async () => Response.json({ ...settings, muted }));

	const screen = await render(Directory, {
		data: { ...data, listing: { characters, cursor: 'next' } },
		params: { world: world.did },
		form: null
	});

	const pilot = screen.getByRole('link', { name: /Pilot/ });
	const hidden = screen.getByText(/Scout|Spies|Shark|Reef/);
	await expect.element(pilot).toBeVisible();
	await expect.element(screen.getByRole('heading', { name: 'Guild' })).toBeVisible();
	await expect.element(hidden).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'List', exact: true }).click();
	await expect.element(pilot).toBeVisible();
	await expect.element(hidden).not.toBeInTheDocument();
	muted = [characters[0].author];
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(screen.getByText(/hidden by your safety settings/)).toBeVisible();
	await expect.element(pilot).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('link', { name: 'More characters' }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/characters?cursor=next');
});
