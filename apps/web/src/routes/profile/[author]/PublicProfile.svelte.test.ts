import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../../app.css';
import { replies } from '../../../../test/member-requests.js';
import PublicCard from '../../characters/public/[author]/[rkey]/+page.svelte';
import { readSearch } from '../../search/search.js';
import Profile from './+page.svelte';

const author = 'did:plc:abcdefghijklmnopqrstuvwx';
const rkey = '3jzfcijpj2z2a';
const handle = 'mariner.test';

const data = {
	session: null,
	handle,
	profile: {
		author,
		cid: 'bafy-profile',
		displayName: 'The Mariner',
		description: 'Sailing north'
	},
	characters: [
		{
			uri: `at://${author}/at.motet.pilot.character/${rkey}`,
			cid: 'bafy-card',
			rkey,
			name: 'Tern',
			sheet: { epithet: 'Navigator' },
			summary: 'The lighthouse keeper',
			createdAt: '2026-03-01T12:15:00Z'
		}
	]
};

const safety = {
	revision: 'current',
	content: 'warn',
	spoilers: 'hide',
	muted: [],
	blocked: [],
	words: []
};

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A handle can move to another player. It must not select whose posts or cards open.
it('opens public cards and newest posts by DID on a narrow phone', async () => {
	await page.viewport(320, 720);

	const screen = await render(Profile, {
		data: { ...data, profile: { ...data.profile, pronouns: 'x'.repeat(64) } }
	});

	await expect
		.element(screen.getByRole('link', { name: /Tern.*Navigator/ }))
		.toHaveAttribute('href', `/characters/public/did%3Aplc%3Aabcdefghijklmnopqrstuvwx/${rkey}`);
	const link = screen.getByRole('link', { name: 'Public posts' }).element();
	const url = new URL(link.getAttribute('href') ?? '', location.origin);
	expect(url.pathname).toBe('/search');
	expect(readSearch(url.searchParams)).toMatchObject({
		kind: 'posts',
		by: author,
		sort: 'newest',
		spoilers: false,
		issue: ''
	});
	await screen.getByRole('button', { name: 'More for The Mariner' }).click();
	await screen.getByRole('button', { name: 'View record' }).click();
	const dialog = screen.getByRole('dialog', { name: 'Record details' });
	await expect.element(dialog).toHaveTextContent(`at://${author}/at.motet.pilot.profile/self`);
	expect(dialog.element().scrollWidth).toBeLessThanOrEqual(dialog.element().clientWidth);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
});

// A reused profile can carry an old reader's reveal or unsent report into a new account.
it('drops revealed cards and report drafts on account changes and reserves editing for the author', async () => {
	const visitor = { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle };
	replies(
		Response.json({ ...safety, words: ['navigator'] }),
		Response.json({ ...safety, blocked: [author] }),
		Response.json(safety)
	);
	const screen = await render(Profile, { data: { ...data, session: visitor } });
	const card = screen.getByRole('link', { name: /Tern/ });
	await expect.element(screen.getByText('Muted word')).toBeVisible();
	await expect.element(card).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Show' }).click();
	await expect.element(card).toBeVisible();
	await expect.element(screen.getByRole('link', { name: 'Edit profile' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'More for The Mariner' }).click();
	await screen.getByRole('button', { name: 'Report account' }).click();
	await screen.getByRole('textbox').fill('Private report');
	await screen.rerender({
		data: { ...data, session: { did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb', handle: 'blocked.test' } }
	});
	await expect.element(screen.getByText('Blocked')).toBeVisible();
	await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
	await expect.element(card).not.toBeInTheDocument();
	await expect.element(screen.getByText('Sailing north')).not.toBeInTheDocument();
	await screen.rerender({ data: { ...data, session: { did: author, handle } } });
	await expect.element(card).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'Edit profile' }))
		.toHaveAttribute('href', '/settings#profile');
});

// A link can split a muted word. The preview is itself a link, so it must not nest a second target.
it('checks the readable bio and keeps the preview linked to the card, not its first mention', async () => {
	const path = '/profile/did%3Aweb%3Aharbour.test';
	const description = `Light[house](${path}) keeper`;
	const session = { did: 'did:web:visitor.test', handle: 'visitor.test' };
	replies(Response.json({ ...safety, words: ['lighthouse'] }));

	const screen = await render(Profile, {
		data: {
			...data,
			session,
			profile: { ...data.profile, description },
			characters: [{ ...data.characters[0], summary: `Crew of [the Wave](${path})` }]
		}
	});

	const mention = screen.getByRole('link', { name: 'house' });
	await expect.element(screen.getByText('Muted word')).toBeVisible();
	await expect.element(mention).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Show' }).click();
	await expect.element(mention).toHaveAttribute('href', path);
	const shelf = screen.getByRole('region', { name: 'Public characters' });
	await expect.element(shelf.getByRole('link')).toHaveTextContent('Crew of the Wave');
	await expect
		.element(shelf.getByRole('link'))
		.toHaveAttribute('href', `/characters/public/${encodeURIComponent(author)}/${rkey}`);
});

// A list index or a handle would give the wrong address after a reorder or account rename.
it('offers the selected public card for manual copy, even when two cards share a name', async () => {
	if (navigator.clipboard)
		vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error());
	const second = '3mbw7n5hz2222';

	const sibling = {
		...data.characters[0],
		rkey: second,
		uri: `at://${author}/at.motet.pilot.character/${second}`,
		cid: 'bafy-other'
	};

	const screen = await render(Profile, {
		data: { ...data, characters: [...data.characters, sibling] }
	});

	await screen.getByRole('button', { name: 'Copy link to Tern' }).last().click();
	await expect
		.element(screen.getByRole('textbox', { name: 'Public link to Tern' }))
		.toHaveValue(
			`${location.origin}/characters/public/did%3Aplc%3Aabcdefghijklmnopqrstuvwx/${second}`
		);
});

// A direct link must not expose a muted custom answer or carry a reveal to the next reader.
it('keeps the whole sheet and share actions behind current safety settings on a direct visit', async () => {
	const session = { did: 'did:web:visitor.test', handle: 'visitor.test' };

	const card = {
		...data.characters[0],
		sheet: {
			fields: [{ id: 'motive', kind: 'long', label: 'Goal', required: true }],
			answers: [
				{ id: 'motive', value: ['Find the [lost](/profile/did%3Aweb%3Aharbour.test) ship'] }
			]
		}
	};

	replies(
		Response.json({ ...safety, words: ['lost ship'] }),
		Response.json({ ...safety, blocked: [author] })
	);
	const screen = await render(PublicCard, { data: { author, card, session } });
	const copy = screen.getByRole('button', { name: 'Copy link to Tern' });
	await expect.element(screen.getByText('Muted word')).toBeVisible();
	await expect.element(copy).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Show' }).click();
	await expect.element(copy).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'lost' }))
		.toHaveAttribute('href', '/profile/did%3Aweb%3Aharbour.test');
	await screen.rerender({
		data: { author, card, session: { did: 'did:web:other.test', handle: 'other.test' } }
	});
	await expect.element(screen.getByText('Hidden by safety settings')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	await expect.element(copy).not.toBeInTheDocument();
});
