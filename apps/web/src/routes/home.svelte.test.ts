import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
import '../app.css';
import HomePage from './+page.svelte';
import WorldSearch from './WorldSearch.svelte';

const empty = {
	session: null,
	offerSignup: false,
	memberPlayEnabled: true,
	yours: null,
	discover: { worlds: [] }
};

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

	// A guest link must not start signup on a GET or send invite codes to another origin.
	it('takes an invited guest to the local signup form without starting OAuth', async () => {
		const screen = await render(HomePage, { data: { ...empty, offerSignup: true } });
		await expect
			.element(screen.getByRole('link', { name: 'Use an invite code' }))
			.toHaveAttribute('href', '/sign-in#signup');
		await expect.element(screen.getByRole('link', { name: 'Start a World' })).toBeVisible();
	});

	// Device history isn't membership. A directory outage must not remove recent or member navigation.
	it('keeps visited Worlds in visit order and offers a separate member entry during a directory outage', async () => {
		recordRecentWorld({
			did: 'did:plc:amber',
			handle: 'amber.example.net',
			displayName: 'Amber Keep'
		});
		recordRecentWorld({
			did: 'did:plc:zelda',
			handle: 'zelda.example.net',
			displayName: 'Zelda Reach'
		});

		const screen = await render(HomePage, {
			data: {
				session: { did: 'did:plc:reader', handle: 'reader.example.net' },
				memberPlayEnabled: true,
				offerSignup: false,
				discover: null,
				yours: { worlds: [] }
			}
		});

		const links = screen.getByRole('region', { name: 'Recent Worlds' }).getByRole('link');
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Azelda');
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Aamber');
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

		// Earlier visits used a handle instead of a DID for the destination.
		localStorage.setItem(
			'motet.recentWorlds.v1',
			JSON.stringify(addresses.map((actor) => ({ actor, name: 'Amber Keep' })))
		);

		const screen = await render(HomePage, { data: empty });
		const recent = screen.getByRole('region', { name: 'Recent Worlds' });

		for (const address of addresses) {
			const link = recent.getByRole('link', { name: address });
			await expect.element(link.getByText('Amber Keep')).toBeVisible();
			await expect.element(link).toHaveAttribute('href', `/w/${address}`);
			await expect.element(link.getByText(address)).toBeVisible();
		}
	});

	// Old invalid addresses cannot be recovered, but an identity change must
	// neither erase unrelated visits nor redirect the reader to a new owner.
	it('pins visits to the original World as a handle moves', async () => {
		const handle = 'amber.example.net';
		localStorage.setItem(
			'motet.recentWorlds.v1',
			JSON.stringify([
				{ actor: null, name: 'bad entry' },
				{ actor: '../admin', name: 'bad link' },
				{ actor: 'handle.invalid', name: 'handle.invalid' },
				{ actor: handle, name: 'Old name' },
				{ actor: 'unrelated.example.net', name: 'Another World' }
			])
		);
		recordRecentWorld({ did: 'did:plc:first', handle });
		recordRecentWorld({ did: 'did:plc:second', handle, displayName: 'x'.repeat(33_000) });
		const screen = await render(HomePage, { data: empty });
		const links = screen.getByRole('region', { name: 'Recent Worlds' }).getByRole('link');
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Asecond');
		await expect.element(links.nth(0)).toHaveTextContent(handle);
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Afirst');
		await expect.element(links.nth(1)).not.toHaveTextContent(handle);
		await expect.element(links.nth(1)).toHaveTextContent('did:plc:first');
		await expect.element(links.nth(2)).toHaveAttribute('href', '/w/unrelated.example.net');
		expect(links.elements()).toHaveLength(3);
		expect(document.body.textContent).not.toContain('handle.invalid');
	});

	// The relay uses the same sentinel for every unresolved handle, including unrelated groups.
	it('keeps unlabelled groups out of Discover but leaves admitted Worlds reachable by ID', async () => {
		const groups = [
			{ did: 'did:plc:spring', handle: 'handle.invalid' },
			{ did: 'did:plc:autumn', handle: 'HANDLE.INVALID', displayName: '  ' }
		];

		const worlds = [
			...groups,
			{ did: 'did:plc:winter', displayName: 'Winter', handle: 'handle.invalid' },
			{ did: 'did:plc:summer', handle: 'summer.example.net' }
		];

		const screen = await render(HomePage, {
			data: {
				...empty,
				session: { did: 'did:plc:reader', handle: 'reader.example.net' },
				discover: { worlds },
				yours: { worlds: groups }
			}
		});

		const discover = screen.getByRole('region', { name: 'Discover' });
		await expect.element(discover.getByRole('link', { name: /Winter/ })).toBeVisible();
		await expect.element(discover.getByRole('link', { name: 'summer.example.net' })).toBeVisible();
		const posted = screen.getByRole('region', { name: 'Worlds with your public posts' });

		for (const { did } of groups) {
			await expect.element(discover.getByText(did)).not.toBeInTheDocument();
			await expect
				.element(posted.getByRole('link', { name: did }))
				.toHaveAttribute('href', `/w/${encodeURIComponent(did)}`);
		}

		expect(document.body.textContent).not.toMatch(/handle\.invalid/i);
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
