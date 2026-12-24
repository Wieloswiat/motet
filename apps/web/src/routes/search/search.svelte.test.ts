import { render } from 'vitest-browser-svelte';
import { page } from 'vitest/browser';
import { expect, it } from 'vitest';
import '../../app.css';
import { getPreferences, updatePreferences } from '#lib/motet/preferences.js';
import Search from './+page.svelte';
import SavedSearches from './SavedSearches.svelte';
import { readSearch } from './search.js';

const guest = { session: null, memberPlayEnabled: false, mine: false, paged: false, yours: null };
const author = 'did:plc:writer';
const world = 'did:plc:shore';

const post = {
	author,
	world,
	uri: `at://${author}/at.motet.pilot.post/abc`,
	scene: 'ferry',
	title: 'At the gate',
	worldName: 'North',
	characterName: 'María',
	lane: 'ic',
	place: { epoch: 3, seq: 107 },
	snippet: 'The <script> sign & [gate]'
};

// A bare scene link strands readers on page one. Unescaped query metacharacters can also break rendering.
it('opens the actual admission and carries the filters forward on a narrow screen', async () => {
	await page.viewport(375, 780);

	const filters = readSearch(
		new URLSearchParams({
			kind: 'posts',
			q: '[gate] as:María lane:ic',
			genre: 'Mystery,Fantasy',
			archived: 'false'
		})
	);

	const screen = await render(Search, {
		data: { ...guest, filters, groups: [{ kind: 'posts', hits: [post], cursor: '24' }] }
	});

	const result = screen.getByRole('link', { name: /María.*gate/ });
	await expect
		.element(result)
		.toHaveAttribute('href', '/w/did%3Aplc%3Ashore/play/ferry?from=3:107');
	await expect.element(result).toHaveTextContent('The <script> sign & [gate]');
	const next = screen.getByRole('link', { name: 'Next page' }).element();
	const params = new URL(next.getAttribute('href') ?? '', location.origin).searchParams;
	expect(params.get('cursor')).toBe('24');
	expect(readSearch(params)).toEqual(filters);
	await screen.getByRole('button', { name: /Filters/ }).click();
	await screen.getByRole('button', { name: 'Remove Mystery' }).click();
	await screen.getByRole('button', { name: 'Out of character' }).click();
	await expect.element(screen.getByText('In and out of character')).toBeVisible();
	const form = document.querySelector('form');

	if (!form) throw new Error('Missing search form');
	const fields = new FormData(form);
	expect(fields.get('genre')).toBe('Fantasy');
	expect(fields.has('lane')).toBe(false);
	expect(fields.get('archived')).toBe('false');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
});

// Checking only for the presence of the reader setting hides every tab count even after opting back in.
it('shows the partial result count again after turning off hidden counts', async () => {
	const filters = readSearch(new URLSearchParams({ kind: 'posts', q: 'gate' }));

	const screen = await render(Search, {
		data: { ...guest, filters, groups: [{ kind: 'posts', hits: [post], cursor: '24' }] }
	});

	const tabs = screen.getByRole('navigation', { name: 'Result types' });
	const count = tabs.getByText('1+', { exact: true });
	const previous = getPreferences();

	try {
		updatePreferences({ hideCounts: true });
		await expect.element(count).not.toBeVisible();
		updatePreferences({ hideCounts: false });
		await expect.element(count).toBeVisible();
	} finally {
		updatePreferences(previous);
	}
});

// A collapsed required field must not leave the mobile Search button apparently unresponsive.
it('reopens the mobile filters if the chosen World is missing', async () => {
	await page.viewport(375, 780);
	const filters = readSearch(new URLSearchParams({ kind: 'worlds' }));
	const screen = await render(Search, { data: { ...guest, filters, groups: [] } });
	await screen.getByRole('button', { name: /Filters/ }).click();
	await screen.getByText('One World', { exact: true }).click();
	await screen.getByRole('button', { name: /Filters/ }).click();
	await screen.getByRole('button', { name: 'Search', exact: true }).click();
	await expect.element(screen.getByRole('textbox', { name: 'Public World' })).toBeVisible();
});

// A partial outage must not turn a successful profile or character search into a blank page.
it('preserves public profile and character links when a different result kind fails', async () => {
	await page.viewport(1180, 900);
	const filters = readSearch(new URLSearchParams({ kind: 'all', q: 'North' }));
	const rkey = '3m3ytp5js6222';

	const screen = await render(Search, {
		data: {
			...guest,
			filters,
			groups: [
				{
					kind: 'worlds',
					worlds: [{ did: world, displayName: 'North', description: 'The northern shore.' }]
				},
				{ kind: 'posts', error: 'unavailable' },
				{
					kind: 'characters',
					hits: [
						{ author, title: 'North Wind', uri: `at://${author}/at.motet.pilot.character/${rkey}` }
					]
				},
				{
					kind: 'people',
					hits: [
						{ author, title: 'Northern Reader', uri: `at://${author}/at.motet.pilot.profile/self` }
					]
				}
			]
		}
	});

	await expect.element(screen.getByRole('alert')).toHaveTextContent('Posts couldn’t be loaded');
	await expect
		.element(screen.getByRole('link', { name: /northern shore/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Ashore');
	await expect
		.element(screen.getByRole('link', { name: /North Wind/ }))
		.toHaveAttribute('href', `/characters/public/did%3Aplc%3Awriter/${rkey}`);
	await expect
		.element(screen.getByRole('link', { name: /Northern Reader/ }))
		.toHaveAttribute('href', '/profile/did%3Aplc%3Awriter');
});

// A saved recruitment notice can outlive an open call. It must not advertise an invitation-only World.
it('uses a notice as the World description only while recruiting', async () => {
	const filters = readSearch(new URLSearchParams({ kind: 'worlds' }));

	const worlds = [
		{
			did: world,
			displayName: 'North',
			joinPolicy: 'invite',
			config: { recruiting: { notice: 'Old call' } }
		},
		{
			did: 'did:plc:south',
			displayName: 'South',
			joinPolicy: 'open',
			config: { recruiting: { notice: 'Seeking a crew' } }
		},
		{
			did: 'did:plc:east',
			displayName: 'East',
			joinPolicy: 'open',
			config: { archived: true, recruiting: { notice: 'Crew wanted' } }
		}
	];

	const screen = await render(Search, {
		data: { ...guest, filters, groups: [{ kind: 'worlds', worlds }] }
	});

	await expect
		.element(screen.getByRole('link', { name: /North/ }))
		.not.toHaveTextContent('Old call');
	await expect
		.element(screen.getByRole('link', { name: /South/ }))
		.toHaveTextContent('Seeking a crew');
	const archived = screen.getByRole('link', { name: /East/ });
	await expect.element(archived).toHaveTextContent('Archived');
	await expect.element(archived).not.toHaveTextContent(/Open|Crew wanted/);
});

// A stale cross-World URI must not send readers to another article with the same page key.
it('opens the exact Lore page in its publishing World', async () => {
	const filters = readSearch(new URLSearchParams({ kind: 'lore', q: 'North' }));
	const rkey = '3m3ytp5js6222';

	const valid = {
		world,
		worldName: 'North Shore',
		title: 'North Pier',
		uri: `at://${world}/at.motet.pilot.page/${rkey}`
	};

	const mismatched = { ...valid, world: 'did:plc:south', title: 'North Dock' };

	const screen = await render(Search, {
		data: { ...guest, filters, groups: [{ kind: 'lore', hits: [valid, mismatched] }] }
	});

	await expect
		.element(screen.getByRole('link', { name: /North Pier/ }))
		.toHaveAttribute('href', `/w/did%3Aplc%3Ashore/lore?page=${rkey}`);
	await expect.element(screen.getByRole('link', { name: /North Dock/ })).not.toBeInTheDocument();
});

// Expanding the search to spoilers is not consent to reveal every matching snippet.
it('folds labeled matches without hiding ordinary posts on the same results page', async () => {
	const filters = readSearch(new URLSearchParams({ kind: 'posts', spoilers: 'true' }));
	const labeled = { ...post, uri: `${post.uri}2`, snippet: 'The secret ending', labeled: true };

	const screen = await render(Search, {
		data: { ...guest, filters, groups: [{ kind: 'posts', hits: [post, labeled] }] }
	});

	await expect.element(screen.getByText('The secret ending')).not.toBeVisible();
	await expect.element(screen.getByText('The <script> sign & [gate]')).toBeVisible();
	await screen.getByText('Show', { exact: true }).click();
	await expect.element(screen.getByText('The secret ending')).toBeVisible();
});

// Shared browsers must not show the previous account's searches.
it('stores only an explicitly saved public filter for the current player', async () => {
	const filters = readSearch(
		new URLSearchParams({ kind: 'scenes', q: 'Coast by:@writer.example.net' })
	);

	const first = await render(SavedSearches, { account: author, filters });
	await first.getByRole('button', { name: 'Save this search' }).click();
	await expect.element(first.getByRole('link', { name: /Coast/ })).toBeVisible();
	await first.unmount();
	const next = await render(SavedSearches, { account: 'did:plc:other', filters });
	await expect.element(next.getByRole('link', { name: /Coast/ })).not.toBeInTheDocument();
	await next.unmount();
	const again = await render(SavedSearches, { account: author, filters });
	await again.getByRole('button', { name: /Remove saved search/ }).click();
	await expect.element(again.getByRole('link', { name: /Coast/ })).not.toBeInTheDocument();
});
