import { afterEach, expect, it } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { setPlace } from './play/reading.js';
import '../../../app.css';
import Overview from './+page.svelte';

const alice = { did: 'did:plc:alice', handle: 'alice.example.net' };
const bob = { did: 'did:plc:bob', handle: 'bob.example.net' };

const world = {
	did: 'did:plc:harbour',
	displayName: 'The harbour',
	joinPolicy: 'approval',
	config: {
		rules: 'Take turns.',
		announcement: { title: 'The last bell', body: 'The city gates close at sunset.' }
	}
};

const data = {
	world,
	session: alice,
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false,
	invalidScenes: false,
	hasMoreScenes: true,
	scenesUnavailable: false,
	scenes: [
		{ key: 'bay', title: 'Deep water', state: 'open', cast: [bob.did], openedBy: alice.did },
		{ key: 'pier', title: 'At the pier', state: 'open', cast: [alice.did], openedBy: bob.did }
	],
	played: {
		author: alice.did,
		cards: [{ name: 'Sailor', rkey: '3jzfcijpj2z2a', sceneCount: 1 }],
		more: true
	}
};

const props = { params: { world: world.did }, form: null, data };

afterEach(() => {
	localStorage.removeItem(`motet.publicPlaces.v1:${alice.did}`);
	localStorage.removeItem('motet.recentWorlds.v1');
});

// A scene opener can leave the cast. Switching accounts must not reuse their card or bookmark.
it('separates the active cast from the rest of the World and resumes only this account’s place', async () => {
	await page.viewport(390, 844);
	setPlace(alice.did, world.did, 'pier', { epoch: 2, seq: 4 });
	const screen = await render(Overview, props);
	const mine = screen.getByRole('region', { name: 'Your scenes' });
	const other = screen.getByRole('region', { name: 'Elsewhere in this World' });
	await expect
		.element(mine.getByRole('link', { name: /At the pier/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/play/pier?from=2:4');
	await expect.element(other.getByText('Deep water')).toBeVisible();
	await expect.element(mine.getByText('Deep water')).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('link', { name: /Sailor/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/characters/did%3Aplc%3Aalice/3jzfcijpj2z2a');
	await expect
		.element(screen.getByRole('link', { name: 'All your characters here' }))
		.toBeVisible();
	await screen.rerender({ data: { ...data, session: bob } });
	await expect.element(mine.getByText('Deep water')).toBeVisible();
	await expect
		.element(other.getByRole('link', { name: /At the pier/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/play/pier');
	await expect.element(screen.getByText('Sailor')).not.toBeInTheDocument();
});

// Losing the first page must not imply an empty World or withhold the terms from visitors.
it('keeps public announcements, rules and a way to apply when scene discovery fails', async () => {
	const screen = await render(Overview, {
		...props,
		data: { ...data, session: null, played: null, scenes: [], scenesUnavailable: true }
	});

	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect
		.element(screen.getByText('This World has no public scenes yet.'))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('article', { name: 'The last bell' }))
		.toHaveTextContent('The city gates close at sunset.');
	await expect.element(screen.getByText('Take turns.')).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'Apply to join' }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/apply');
	await expect.element(screen.getByRole('link', { name: 'Open scene' })).not.toBeInTheDocument();
});
