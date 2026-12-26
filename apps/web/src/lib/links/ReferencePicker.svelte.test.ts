import { page as appPage } from '$app/state';
import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import ReferencePicker from './ReferencePicker.svelte';

const world = 'did:web:harbour.example';
const author = 'did:web:alice.example';
const rkey = '3mbw7n5hz2222';
const handle = 'alice.example';
const uri = `at://${author}/at.motet.pilot.character/${rkey}`;

const profile = {
	author,
	title: 'Alice',
	authorHandle: handle,
	uri: `at://${author}/at.motet.pilot.profile/self`
};

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A keyed relationship must survive identical titles. The page being edited
// is not a candidate, even when it would be the first search match.
it('uses the parent breadcrumb to narrow duplicate page names without linking to self', async () => {
	await page.viewport(320, 740);

	const self = {
		page: rkey,
		title: 'Pier',
		cid: 'cid',
		updatedAt: '2026-02-01T10:00:00Z',
		matches: true,
		stub: false,
		links: []
	};

	const north = { ...self, title: 'North', page: '3mbw7n5hz2223' };
	const pier = { ...self, parent: north.page, page: '3mbw7n5hz2224' };

	const otherPages = Array.from({ length: 23 }, (_, i) => ({
		...self,
		title: `Island ${i}`,
		page: `3mbw7n5hz222${'abcdefghijklmnopqrstuvwxyz'[i]}`
	}));

	const onpick = vi.fn();
	const oncancel = vi.fn();

	const screen = await render(ReferencePicker, {
		world,
		initial: 'lore',
		pages: [self, ...otherPages, north, pier],
		excludePage: self.page,
		onpick,
		oncancel
	});

	const input = screen.getByRole('combobox', { name: 'Search lore' });
	await screen.getByRole('button', { name: 'Next page' }).click();
	await expect.element(screen.getByRole('option')).toHaveTextContent('Pier');
	await userEvent.keyboard('{Enter}');
	expect(onpick).not.toHaveBeenCalled();
	await input.fill('pier');
	await expect.element(screen.getByRole('option')).toHaveTextContent('North');
	await input.fill('north');
	await userEvent.keyboard('{ArrowUp}{Enter}');
	expect(onpick).toHaveBeenCalledWith({ kind: 'lore', world, page: pier.page }, 'Pier');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await userEvent.keyboard('{Escape}');
	expect(oncancel).toHaveBeenCalledOnce();
});

// Broad search omits zero-post listings from its World filter. Searching it
// first would hide a newly registered card or link outside the World.
it('links zero-post characters here, and global cards only after widening the search', async () => {
	const card = { name: 'Sailor', uri, rkey, cid: 'cid' };
	vi.stubGlobal('fetch', async (url: string) => {
		const { pathname, searchParams } = new URL(url, location.origin);

		if (pathname.endsWith('.listWorldCharacters') && searchParams.get('world') === world)
			return Response.json({
				characters: [{ author, card, handle, posts: 0, listingCid: 'listed' }]
			});

		if (searchParams.get('kind') === 'characters' && !searchParams.has('world'))
			return Response.json({ hits: [{ title: 'Pilot', author, uri }] });

		return Response.error();
	});
	const onpick = vi.fn();

	const screen = await render(ReferencePicker, {
		world,
		initial: 'characters',
		onpick,
		oncancel: vi.fn()
	});

	await screen.getByRole('option', { name: /Sailor/ }).click();
	expect(onpick).toHaveBeenLastCalledWith({ kind: 'character', author, world, rkey }, 'Sailor');
	await screen.getByRole('checkbox', { name: /outside/ }).click();
	await screen.getByRole('option', { name: /Pilot/ }).click();
	expect(onpick).toHaveBeenLastCalledWith({ kind: 'character', author, rkey }, 'Pilot');
});

// A player can leave a search behind while the profile check is in flight.
// A delayed success must not insert the old name into the new selection.
it('does not link a stale or reassigned profile after changing the query', async () => {
	const late = Promise.withResolvers<Response>();
	const current = { author, displayName: 'Alice', cid: 'cid' };

	const replies = [
		late.promise,
		Response.json({ profile: current, handle: 'other.example' }),
		Response.json({ profile: current, handle })
	];

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		const { pathname, searchParams } = new URL(url, location.origin);

		if (init.credentials !== 'omit') return Response.error();

		if (searchParams.get('kind') === 'people') return Response.json({ hits: [profile] });

		if (pathname.endsWith('.getPublicProfile')) return replies.shift();

		return Response.error();
	});
	const onpick = vi.fn();
	const screen = await render(ReferencePicker, { query: '@alice', onpick, oncancel: vi.fn() });
	const option = screen.getByRole('option', { name: /@alice.example/ });
	await option.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking profile');
	await screen.getByRole('combobox').fill('Alice');
	late.resolve(Response.json({ profile: current, handle }));
	await option.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('profile changed');
	expect(onpick).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Retry' }).click();
	await option.click();
	await expect
		.poll(() => onpick.mock.calls)
		.toEqual([[{ kind: 'profile', author }, '@alice.example']]);
});

// The same DID and label can describe either an assigned handle or just a display name.
// A label-only check would accept the old result without showing the new identity.
it.each([
	{ change: 'loses', previous: handle, current: undefined },
	{ change: 'gains', previous: undefined, current: handle }
])(
	'requires a new choice when a player $change a handle matching their name',
	async ({ previous, current }) => {
		const title = `@${handle}`;
		vi.stubGlobal('fetch', async (url: string) => {
			const { pathname, searchParams } = new URL(url, location.origin);

			if (searchParams.get('kind') === 'people') {
				const authorHandle = searchParams.get('q') === '@alice' ? previous : current;

				return Response.json({ hits: [{ ...profile, title, authorHandle }] });
			}

			if (pathname.endsWith('.getPublicProfile') && searchParams.get('author') === author)
				return Response.json({
					profile: { author, displayName: title, cid: 'cid' },
					handle: current
				});

			return Response.error();
		});
		const onpick = vi.fn();
		const screen = await render(ReferencePicker, { query: '@alice', onpick, oncancel: vi.fn() });
		const option = screen.getByRole('option', { name: /@alice.example/ });
		await option.click();
		await expect.element(screen.getByRole('alert')).toHaveTextContent('profile changed');
		expect(onpick).not.toHaveBeenCalled();

		await screen.getByRole('combobox').fill(title);
		await option.click();
		await expect.poll(() => onpick.mock.calls).toEqual([[{ kind: 'profile', author }, title]]);
	}
);

const actor = 'did:web:reader.example';
const muted = 'did:web:muted.example';
const blocked = 'did:web:blocked.example';

const safety = {
	revision: 'v1',
	blocked: [blocked],
	muted: [muted],
	words: ['CAFE\u0301'],
	content: 'warn',
	spoilers: 'warn'
};

function sailors(author: string) {
	return Array.from({ length: 24 }, (_, i) => {
		const rkey = `3mbw7n5hz222${'abcdefghijklmnopqrstuvwxyz'[i]}`;

		return {
			author,
			posts: 0,
			sceneCount: 0,
			listingCid: 'listed',
			card: {
				uri: `at://${author}/at.motet.pilot.character/${rkey}`,
				rkey,
				name: 'Sailor',
				cid: 'card',
				createdAt: '2026-03-01T10:00:00Z'
			}
		};
	});
}

// Safety failures must not fall back to guest results. A fully hidden page
// must not strand the writer, leak options or start an automatic scan.
it('reaches visible World cards beyond a muted page only on request', async () => {
	vi.spyOn(appPage, 'data', 'get').mockReturnValue({ session: { did: actor } });
	const pending = Promise.withResolvers<Response>();
	const reads: Request[] = [];
	const onpick = vi.fn();

	const hidden = sailors(muted);

	const characters = [
		{ author: blocked, card: { uri: uri.replace(author, blocked), rkey, name: 'Pilot' } },
		{
			author,
			card: {
				uri: `${uri.slice(0, -1)}3`,
				rkey: `${rkey.slice(0, -1)}3`,
				name: 'Barista',
				summary: 'Café'
			}
		},
		{ author, card: { uri, rkey, name: 'Captain' } }
	];

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		reads.push(new Request(new URL(url, location.origin), init));

		if (url.endsWith('.moderationSafety'))
			return reads.length === 1 ? pending.promise : Response.json(safety);

		const { pathname, searchParams } = new URL(url, location.origin);

		if (!pathname.endsWith('.listWorldCharacters') || searchParams.get('world') !== world)
			return Response.error();

		return searchParams.get('cursor') === '24'
			? Response.json({ characters })
			: Response.json({ characters: hidden, cursor: '24' });
	});

	const screen = await render(ReferencePicker, {
		world,
		initial: 'characters',
		onpick,
		oncancel: vi.fn()
	});

	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking safety');
	pending.resolve(new Response(null, { status: 503 }));
	await expect.element(screen.getByRole('alert')).toHaveTextContent('safety settings');
	await userEvent.keyboard('{ArrowDown}{Enter}');
	expect(reads).toHaveLength(1);
	expect(onpick).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Retry' }).click();
	const next = screen.getByRole('button', { name: 'Next page' });
	await expect.element(next).toBeEnabled();
	await expect.element(screen.getByRole('option')).not.toBeInTheDocument();
	await userEvent.keyboard('{ArrowDown}{Enter}');
	expect(onpick).not.toHaveBeenCalled();
	expect(reads).toHaveLength(3);
	await next.click();
	await expect.element(screen.getByRole('option')).toHaveTextContent('Captain');
	await expect.element(screen.getByRole('combobox')).toHaveFocus();
	await userEvent.keyboard('{ArrowDown}{Enter}');
	expect(onpick.mock.calls).toEqual([[{ kind: 'character', world, author, rkey }, 'Captain']]);
	expect(reads).toHaveLength(4);

	for (const check of reads.slice(0, 2)) {
		expect(await check.json()).toEqual({ actor, action: 'get' });
		expect(check.headers.get('X-Motet-Account')).toBe(actor);
	}

	for (const request of reads.slice(2)) expect(request.credentials).toBe('omit');
	await screen.getByRole('button', { name: 'First page' }).click();
	await expect.element(next).toBeEnabled();
	await expect.element(screen.getByRole('option')).not.toBeInTheDocument();
});

// An old continuation can finish after the writer starts a different search.
// Neither its cursor nor its selected row belongs to the new results.
it('starts a new World search on page one and ignores a late page', async () => {
	const late = Promise.withResolvers<Response>();
	const requested = Promise.withResolvers<void>();
	const onpick = vi.fn();
	const crew = sailors(author);

	vi.stubGlobal('fetch', async (url: string) => {
		const { pathname, searchParams } = new URL(url, location.origin);
		const term = searchParams.get('q');
		const cursor = searchParams.get('cursor');

		if (!pathname.endsWith('.listWorldCharacters') || searchParams.get('world') !== world)
			return Response.error();

		if (term === 'Sailor' && cursor === '24') {
			requested.resolve();

			return late.promise;
		}

		if (cursor) return Response.error();

		if (term === 'Sailor') return Response.json({ characters: crew, cursor: '24' });

		return Response.json({ characters: [{ author, card: { uri, rkey, name: 'Pilot' } }] });
	});

	const screen = await render(ReferencePicker, {
		world,
		initial: 'characters',
		query: 'Sailor',
		onpick,
		oncancel: vi.fn()
	});

	await expect
		.element(screen.getByRole('option', { name: new RegExp(crew[0].card.rkey) }))
		.toBeVisible();
	await userEvent.keyboard('{ArrowDown}');
	await screen.getByRole('button', { name: 'Next page' }).click();
	await requested.promise;
	await screen.getByRole('combobox').fill('Pilot');
	await expect.element(screen.getByRole('option')).toHaveTextContent('Pilot');
	late.resolve(Response.json({ characters: [{ author, card: { uri, rkey, name: 'Sailor' } }] }));
	await userEvent.keyboard('{Enter}');
	expect(onpick.mock.calls).toEqual([[{ kind: 'character', world, author, rkey }, 'Pilot']]);
});

// Another tab can block a player while a profile is checked. Neither the old
// selection nor a later safety reply can cross an account change.
it('drops pending profile picks on safety changes and clears the query on sign-out', async () => {
	vi.spyOn(appPage, 'data', 'get').mockReturnValue({ session: { did: actor } });
	const update = Promise.withResolvers<Response>();
	const late = Promise.withResolvers<Response>();
	const checks = [Response.json(safety), update.promise];
	const onpick = vi.fn();
	vi.stubGlobal('fetch', async (url: string) => {
		if (url.endsWith('.moderationSafety')) return checks.shift();

		if (url.includes('.getPublicProfile')) return late.promise;

		return Response.json({
			hits: [
				{ ...profile, author: blocked, uri: profile.uri.replace(author, blocked), title: 'Ali' },
				{ ...profile, author: muted, uri: profile.uri.replace(author, muted), title: 'Alison' },
				profile
			]
		});
	});
	const screen = await render(ReferencePicker, { query: 'ali', onpick, oncancel: vi.fn() });
	await expect.element(screen.getByRole('option')).toHaveTextContent('Alice');
	await userEvent.keyboard('{Enter}');
	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking profile');
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(screen.getByRole('option')).not.toBeInTheDocument();
	late.resolve(Response.json({ profile: { author, displayName: 'Alice', cid: 'v1' }, handle }));
	window.dispatchEvent(new Event('motet:stale-account'));
	update.resolve(Response.json(safety));
	await expect.element(screen.getByRole('combobox')).toBeDisabled();
	await expect.element(screen.getByRole('combobox')).toHaveValue('');
	await expect.element(screen.getByRole('option')).not.toBeInTheDocument();
	expect(onpick).not.toHaveBeenCalled();
});

// A malformed or private address must not become a search term. A successful lookup
// must not silently retarget a pinned heading at the newest revision.
it('keeps pasted private URLs local and links only the exact public Lore revision', async () => {
	const reads: URL[] = [];
	const version = 'bafyrei' + 'a'.repeat(52);
	const onpick = vi.fn();
	vi.stubGlobal('fetch', async (url: string) => {
		const request = new URL(url, location.origin);
		reads.push(request);

		return Response.json({
			current: {
				page: rkey,
				title: 'Pier',
				cid: request.searchParams.get('version')
			}
		});
	});
	const screen = await render(ReferencePicker, { world, onpick, oncancel: vi.fn() });
	const input = screen.getByRole('combobox');
	await input.fill(`${location.origin}/play/continue?world=${world}&scene=secret`);
	await expect.element(screen.getByRole('status')).toHaveTextContent('public Motet link');
	await userEvent.keyboard('{Enter}');
	await input.fill(`${location.origin}/w/${world}/lore?page=${rkey}&version=${version}#section-3`);
	await expect.element(screen.getByRole('option')).toHaveTextContent('Pier');
	await userEvent.keyboard('{Enter}');
	expect(onpick.mock.calls).toEqual([
		[{ kind: 'lore', world, page: rkey, version, anchor: 'section-3' }, 'Pier']
	]);
	expect(reads).toHaveLength(1);
	expect(Object.fromEntries(reads[0].searchParams)).toEqual({ world, page: rkey, version });
});
