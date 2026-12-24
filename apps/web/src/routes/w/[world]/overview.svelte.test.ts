import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { setPlace } from './play/reading.js';
import '../../../app.css';
import { replies } from '../../../../test/member-requests.js';
import Overview from './+page.svelte';
import Manage from './manage/+page.svelte';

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
	vi.unstubAllGlobals();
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

// A saved recruitment policy must not advertise openings until the World reopens.
it('keeps archive reading and application status available instead of inviting new play', async () => {
	const config = { ...world.config, recruiting: { title: 'Crew wanted' }, archived: true };

	const screen = await render(Overview, {
		...props,
		data: { ...data, world: { ...world, config } }
	});

	const open = screen.getByRole('link', { name: 'Open scene' });
	const apply = screen.getByRole('link', { name: 'Apply to join' });
	await expect.element(screen.getByText('Archived', { exact: true })).toBeVisible();
	await expect.element(screen.getByRole('link', { name: /At the pier/ })).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'Application status' }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/apply');
	await expect.element(open).not.toBeInTheDocument();
	await expect.element(apply).not.toBeInTheDocument();
	await expect.element(screen.getByText('Crew wanted')).not.toBeInTheDocument();
	await screen.rerender({ data });
	await expect.element(open).toBeVisible();
	await expect.element(apply).toBeVisible();
});

// The public projection can lag both transitions. A non-owner still needs the public link.
it.each([true, false])(
	'uses confirmed owner status over the public header (archived: %s)',
	async (archived) => {
		await page.viewport(390, 844);

		const settings = (paused: boolean) => ({
			world: world.did,
			public: true,
			membersOnly: false,
			details: {
				displayName: world.displayName,
				joinPolicy: 'open',
				config: paused ? { archived: true } : {}
			},
			revision: paused ? 'paused' : 'active'
		});

		const original = settings(!archived);
		const updated = settings(archived);
		replies(
			Response.json(original),
			Response.json(updated),
			Response.json(updated),
			Response.json({ error: 'Forbidden' }, { status: 403 })
		);

		const initial = {
			...data,
			world: { did: world.did, ...original.details },
			returnTo: '/manage'
		};

		const screen = await render(Manage, { ...props, data: initial });
		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		const action = archived ? 'Archive' : 'Reopen';
		await button(`${action} World`).click();
		await button(action).click();
		await button(`Confirm ${action.toLowerCase()}`).click();
		await expect
			.element(screen.getByText(archived ? 'World archived.' : 'World reopened.'))
			.toBeVisible();
		const badge = screen.getByText('Archived', { exact: true });

		if (archived) await expect.element(badge).toBeVisible();
		else await expect.element(badge).not.toBeInTheDocument();
		const join = screen.getByRole('link', { name: 'Join World' });
		await expect.element(join).not.toBeInTheDocument();
		await screen.rerender({ data: { ...initial, session: bob } });
		await expect.element(screen.getByRole('alert')).toBeVisible();
		const name = archived ? 'Join World' : 'Application status';
		await expect.element(screen.getByRole('link', { name })).toBeVisible();
	}
);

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
