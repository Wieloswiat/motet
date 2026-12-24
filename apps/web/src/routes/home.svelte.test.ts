import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
import '../app.css';
import HomePage from './+page.svelte';
import WorldSearch from './WorldSearch.svelte';

const empty = { session: null, memberPlayEnabled: true, yours: null, discover: { worlds: [] } };

afterEach(() => {
	localStorage.removeItem('motet.recentWorlds.v1');
});

describe('Motet home page', () => {
	// New readers should see real actions, not demo Worlds or gallery routes.
	it('offers a real start action when there are no public Worlds', async () => {
		const screen = await render(HomePage, { data: empty });
		await expect.element(screen.getByText('No public Worlds yet.')).toBeVisible();
		await expect
			.element(screen.getByRole('link', { name: 'Start a World' }))
			.toHaveAttribute('href', '/new-world');
		expect(document.querySelector('a[href^="/design"], a[href^="/play/continue"]')).toBeNull();
		expect(document.body.textContent).not.toContain('The Gilded Reach');
	});

	// Device history isn't membership. A directory outage must not remove recent or member navigation.
	it('keeps visited Worlds in visit order and offers a separate member entry during a directory outage', async () => {
		recordRecentWorld('amber.example.net', 'Amber Keep');
		recordRecentWorld('zelda.example.net', 'Zelda Reach');

		const screen = await render(HomePage, {
			data: {
				session: { did: 'did:plc:reader', handle: 'reader.example.net' },
				memberPlayEnabled: true,
				discover: null,
				yours: { worlds: [] }
			}
		});

		const links = screen.getByRole('region', { name: 'Recent Worlds' }).getByRole('link');
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/zelda.example.net');
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/amber.example.net');
		await expect
			.element(screen.getByRole('link', { name: 'Your Worlds and invitations' }))
			.toHaveAttribute('href', '/play/continue');
		await expect
			.element(screen.getByRole('alert'))
			.toHaveTextContent('Couldn’t load public Worlds');
		await expect.element(screen.getByText('No public Worlds yet.')).not.toBeInTheDocument();
	});

	// A title alone makes two recent visits indistinguishable, even when the links differ.
	it('distinguishes recent Worlds with the same name by their addresses', async () => {
		const addresses = ['amber.example.net', 'amber.example.org'];

		for (const address of addresses) recordRecentWorld(address, 'Amber Keep');

		const screen = await render(HomePage, { data: empty });
		const recent = screen.getByRole('region', { name: 'Recent Worlds' });

		for (const address of addresses) {
			const link = recent.getByRole('link', { name: address });
			await expect.element(link.getByText('Amber Keep')).toBeVisible();
			await expect.element(link).toHaveAttribute('href', `/w/${address}`);
			await expect.element(link.getByText(address)).toBeVisible();
		}
	});

	// A non-unique or reassigned handle must not send both cards to the same World.
	it('links each public World by DID even if the labels match', async () => {
		const worlds = ['did:plc:first', 'did:plc:second'].map((did) => ({
			did,
			displayName: 'Amber Keep',
			handle: 'amber.example.net'
		}));

		const screen = await render(HomePage, { data: { ...empty, discover: { worlds } } });
		const links = screen.getByRole('link', { name: /Amber Keep/ });
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Afirst');
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Asecond');
	});
});

// A global slash handler must not eat the same key while editing a search term.
it('focuses World search from the keyboard without stealing slashes while typing', async () => {
	const screen = await render(WorldSearch, { query: '' });
	const input = screen.getByRole('searchbox', { name: 'Search Worlds' });
	await userEvent.keyboard('/');
	await expect.element(input).toHaveFocus();
	await userEvent.keyboard('Night/Day');
	await expect.element(input).toHaveValue('Night/Day');
});
