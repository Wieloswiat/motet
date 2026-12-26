import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import '../../../../../../app.css';
import Sheet from './+page.svelte';

const session = { did: 'did:plc:alice', handle: 'alice.example.net' };
const world = { did: 'did:plc:harbour' };
const rkey = '3jzfcijpj2z2a';
const uri = `at://${session.did}/at.motet.pilot.character/${rkey}`;
const date = '2026-01-03T08:00:00Z';

const safety = {
	revision: '1',
	words: [],
	muted: [],
	blocked: [],
	content: 'show',
	spoilers: 'hide'
};

const appearances = ['Pier', 'Harbour', 'Market', 'Crossing'].map((scene, seq) => ({
	scene,
	title: scene,
	place: { epoch: 2, seq },
	posts: 1,
	lastAt: date
}));

const data = {
	world,
	session,
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false,
	entry: {
		author: session.did,
		card: { name: 'Sailor', uri, rkey, cid: 'card', createdAt: date },
		sceneCount: 4,
		posts: 4,
		firstAt: date,
		lastAt: date
	},
	scenes: appearances,
	paged: false,
	cursor: undefined,
	returnTo: '/'
};

function scene(title: string, state: string, cast: string[], characters?: string[]) {
	return {
		uri: `at://${world.did}/at.motet.pilot.scene/${title}`,
		value: { $type: 'at.motet.pilot.scene', openedBy: cast[0], title, state, cast, characters }
	};
}

const params = { world: world.did, author: session.did, rkey };

const scenes = [
	scene('Pier', 'open', [session.did]),
	scene('Harbour', 'closed', [session.did]),
	scene('Market', 'open', ['did:plc:bob'])
];

function replies(...statuses: (Response | Promise<Response>)[]) {
	const reads: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('.listScenes?')) return Response.json({ scenes, cursor: 'next' });

		if (url.endsWith('.moderationSafety')) return Response.json(safety);

		if (!url.endsWith('.membership')) return Response.error();
		reads.push(new Request(new URL(url, location.origin), init));

		return statuses.shift() ?? Response.error();
	});

	return reads;
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// Past appearances can outlive a cast removal, closure or archive. A partial scene
// listing cannot establish permission or erase a link to the admitted place.
// Closing play must still let the author withdraw their listed card.
it('offers a speaker only for an open scene with the author still in the public cast', async () => {
	await page.viewport(390, 844);

	const reads = replies(Response.json({ status: 'member', membersOnly: false }));
	const listed = { ...data, entry: { ...data.entry, listingCid: 'listed' } };
	const screen = await render(Sheet, { data: listed, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await expect
		.element(write)
		.toHaveAttribute(
			'href',
			`/w/did%3Aplc%3Aharbour/play/Pier?character=${encodeURIComponent(uri)}#compose-heading`
		);
	expect(write.elements()).toHaveLength(1);
	expect(reads).toHaveLength(1);
	expect(reads[0].headers.get('X-Motet-Account')).toBe(session.did);
	expect(await reads[0].json()).toEqual({ actor: session.did, world: world.did, action: 'status' });
	await screen.rerender({ data: { ...listed, world: { ...world, config: { archived: true } } } });
	await expect.element(screen.getByRole('button', { name: 'Remove listing' })).toBeVisible();
	await expect.element(write).not.toBeInTheDocument();

	for (const { title, place } of appearances) {
		await expect
			.element(screen.getByRole('link', { name: title, exact: true }))
			.toHaveAttribute('href', `/w/did%3Aplc%3Aharbour/play/${title}?from=2:${place.seq}`);
	}
});

// Leaving a World need not change its signed scene record. Neither that cast nor
// a delayed membership result from the previous visit should restore the shortcut.
it('keeps the admitted place but not the speaker after membership ends', async () => {
	const late = Promise.withResolvers<Response>();

	const reads = replies(
		Response.json({ status: 'member', membersOnly: false }),
		late.promise,
		Response.json({ status: 'outside' })
	);

	const screen = await render(Sheet, { data, params, form: null });
	const tab = screen.getByRole('button', { name: 'Scenes', exact: true });
	const back = screen.getByRole('button', { name: 'Biography', exact: true });
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await tab.click();
	await expect.element(write).toBeVisible();
	await back.click();
	await tab.click();
	await expect.poll(() => reads.length).toBe(2);
	await expect.element(write).not.toBeInTheDocument();
	await back.click();
	await tab.click();
	await expect.poll(() => reads.length).toBe(3);
	late.resolve(Response.json({ status: 'member', membersOnly: false }));
	await new Promise(requestAnimationFrame);
	await expect.element(write).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('link', { name: 'Pier', exact: true }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/play/Pier?from=2:0');
});

// A saved owner isn't the selected player. When they return, the World may
// already be archived even though its public page has not caught up.
it('discards the owner shortcut on account change and respects a live archive', async () => {
	const owner = { status: 'owner', membersOnly: false, members: [], invitations: [] };
	const reads = replies(Response.json(owner), Response.json({ ...owner, archived: true }));
	const screen = await render(Sheet, { data, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await expect.element(write).toBeVisible();
	notifyAccounts([{ did: 'did:plc:bob', handle: 'bob.example.net' }, session]);
	await expect.element(write).not.toBeInTheDocument();
	expect(reads).toHaveLength(1);
	notifyAccounts([session]);
	await expect.poll(() => reads.length).toBe(2);
	await new Promise(requestAnimationFrame);
	await expect.element(write).not.toBeInTheDocument();
});

// The player can have multiple cards in a cast. Matching just the author would
// offer the wrong character, and waiting for an appearance would hide the first post.
it('offers a first post only in visible open scenes assigning this card', async () => {
	await page.viewport(390, 844);
	const other = uri.replace(rkey, '3jzfcijpj2z2b');
	const cast = [session.did];

	const assigned = [
		scene('Dock', 'open', cast, [other, uri]),
		scene('Tower', 'open', cast, [other]),
		scene('Island', 'open', cast),
		scene('Sands', 'closed', cast, [uri]),
		scene('Cove', 'open', cast, [uri]),
		scene('Shore', 'open', ['did:plc:bob'], [uri])
	];

	const requests: string[] = [];
	let words = ['cove'];
	vi.stubGlobal('fetch', async (url: string) => {
		requests.push(url);

		if (url.includes('.listScenes?')) return Response.json({ scenes: assigned, cursor: 'next' });

		if (url.endsWith('.moderationSafety')) return Response.json({ ...safety, words });

		if (url.endsWith('.membership')) return Response.json({ status: 'member', membersOnly: false });

		return Response.error();
	});

	const entry = {
		author: session.did,
		card: data.entry.card,
		sceneCount: 0,
		posts: 0,
		listingCid: 'listed'
	};

	const screen = await render(Sheet, { data: { ...data, entry, scenes: [] }, params, form: null });
	const roles = screen.getByRole('region', { name: 'In the cast' });
	const write = roles.getByRole('link', { name: 'Write as Sailor in Dock' });
	await expect
		.element(write)
		.toHaveAttribute(
			'href',
			`/w/did%3Aplc%3Aharbour/play/Dock?character=${encodeURIComponent(uri)}#compose-heading`
		);
	expect(roles.getByRole('link').elements()).toHaveLength(1);
	await expect.element(screen.getByText('No public appearances yet.')).toBeVisible();

	expect(requests.filter((url) => url.endsWith('.moderationSafety'))).toHaveLength(1);
	words = ['dock'];
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(roles.getByRole('link', { name: 'Write as Sailor in Cove' })).toBeVisible();
	await expect.element(write).not.toBeInTheDocument();
	expect(requests.filter((url) => url.endsWith('.moderationSafety'))).toHaveLength(2);
	expect(requests.filter((url) => url.includes('.listScenes?'))).toHaveLength(1);
	expect(requests.filter((url) => url.endsWith('.membership'))).toHaveLength(1);
	notifyAccounts([{ did: 'did:plc:bob', handle: 'bob.example.net' }, session]);
	await expect.element(roles).not.toBeInTheDocument();
});

// The first page may contain no matching cast. Don't scan ahead or reuse the
// previous page's membership if the World closes between two clicks.
it('checks later casts on request and keeps public appearances when play closes', async () => {
	const cast = [session.did];
	const cursors: (string | null)[] = [];
	let checks = 0;
	vi.stubGlobal('fetch', async (url: string) => {
		if (url.endsWith('.moderationSafety')) return Response.json({ ...safety, words: ['cove'] });

		if (url.endsWith('.membership'))
			return Response.json({ status: 'member', membersOnly: false, archived: ++checks > 1 });

		if (!url.includes('.listScenes?')) return Response.error();
		const cursor = new URL(url, location.origin).searchParams.get('cursor');
		cursors.push(cursor);

		if (!cursor) return Response.json({ scenes: [scene('Bay', 'closed', cast)], cursor: 'Bay' });

		if (cursor === 'Bay')
			return Response.json({
				scenes: [scene('Cove', 'open', cast, [uri]), scene('Dock', 'open', cast, [uri])],
				cursor: 'Dock'
			});

		return Response.json({ scenes: [scene('Pier', 'open', cast)] });
	});

	const screen = await render(Sheet, { data, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	const next = screen.getByRole('button', { name: 'Next cast page' });
	await expect.element(next).toBeVisible();
	expect(cursors).toEqual([null]);
	expect(checks).toBe(0);
	await next.click();
	await expect.element(screen.getByRole('link', { name: 'Write as Sailor in Dock' })).toBeVisible();
	await expect.element(screen.getByText('Cove')).not.toBeInTheDocument();
	expect(cursors).toEqual([null, 'Bay']);
	await next.click();
	await expect.element(screen.getByText('This World is archived.')).toBeVisible();
	expect(cursors).toEqual([null, 'Bay', 'Dock']);
	await expect.element(screen.getByRole('link', { name: /Write as/ })).not.toBeInTheDocument();
	await expect.element(screen.getByRole('link', { name: 'Pier', exact: true })).toBeVisible();
});

// A missing membership grant should not be confused with leaving the World,
// or make published appearances disappear with the shortcut.
it('offers renewal instead of writing when the cast cannot establish membership', async () => {
	replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const screen = await render(Sheet, { data, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(screen.getByRole('link', { name: /Write as/ })).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('link', { name: 'Pier', exact: true }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/play/Pier?from=2:0');
});

// A block must not force the World owner to reveal the sheet to remove a listing.
// A reused confirmation prompt could leak the name even when the sheet stays closed.
it('removes the exact archived listing without showing the blocked player or card', async () => {
	const owner = { did: 'did:plc:owner', handle: 'owner.example.net' };
	const archived = { ...world, config: { archived: true } };

	const entry = {
		...data.entry,
		handle: session.handle,
		displayName: 'Captain Alice',
		card: { ...data.entry.card, summary: 'Secret passage', hasPortrait: true },
		listingCid: 'listing'
	};

	const checked = Promise.withResolvers<Response>();
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(new Request(new URL(url, location.origin), init));

		if (url.endsWith('.moderationSafety')) return checked.promise;

		if (url.endsWith('.manageWorld'))
			return Response.json({
				world: world.did,
				public: true,
				membersOnly: false,
				details: archived
			});

		if (url.endsWith('.manageCharacter'))
			return Response.json({ author: entry.author, world: world.did, rkey });

		return Response.error();
	});

	const screen = await render(Sheet, {
		data: { ...data, world: archived, session: owner, entry },
		params,
		form: null
	});

	const controls = screen.getByRole('button', { name: 'World owner controls' });
	await expect.element(screen.getByText('Checking safety settings…')).toBeVisible();
	await expect.element(controls).not.toBeInTheDocument();
	checked.resolve(Response.json({ ...safety, blocked: [entry.author] }));
	await expect.element(controls).toBeVisible();
	expect(requests).toHaveLength(1);
	await controls.click();
	await screen.getByRole('button', { name: 'Remove listing' }).click();
	await expect.element(screen.getByText('this hidden character')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	await expect
		.element(screen.getByText(/Sailor|Captain Alice|alice.example.net|Secret passage/))
		.not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	await screen.getByRole('button', { name: 'Confirm removal' }).click();
	await expect.element(screen.getByRole('status')).toBeVisible();
	expect(requests).toHaveLength(3);

	for (const request of requests.slice(1))
		expect(request.headers.get('X-Motet-Account')).toBe(owner.did);
	expect(await requests[2].json()).toMatchObject({
		actor: owner.did,
		author: entry.author,
		world: world.did,
		rkey,
		swapRecord: entry.listingCid,
		action: 'remove'
	});
});

// A World link can bypass the public card route. A link-split word, a reveal
// or a response from the previous account must not open the next reader's sheet.
it('checks source and displayed answers and closes a revealed World sheet on an account change', async () => {
	const path = '/profile/did%3Aweb%3Aharbour.test';

	const entry = {
		...data.entry,
		card: {
			...data.entry.card,
			sheet: {
				fields: [{ id: 'motive', kind: 'long', label: 'Goal', required: true }],
				answers: [{ id: 'motive', value: [`Find the light[house](${path})`] }]
			}
		}
	};

	const reader = { did: 'did:plc:bob', handle: 'bob.example.net' };
	const late = Promise.withResolvers<Response>();

	const responses = [
		Response.json({ ...safety, words: ['lighthouse'] }),
		Response.json({ ...safety, words: ['harbour.test'] }),
		late.promise,
		Response.json({ ...safety, blocked: [entry.author] })
	];

	vi.stubGlobal('fetch', async () => responses.shift() ?? Response.error());

	const screen = await render(Sheet, {
		data: { ...data, entry, session: reader },
		params,
		form: null
	});

	const article = screen.getByRole('article');
	const show = screen.getByRole('button', { name: 'Show', exact: true });
	await expect.element(show).toBeVisible();
	await expect.element(article).not.toBeInTheDocument();
	await show.click();
	await expect.element(screen.getByRole('link', { name: 'house' })).toHaveAttribute('href', path);
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(show).toBeVisible();
	await expect.element(article).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(screen.getByText('Checking safety settings…')).toBeVisible();
	await screen.rerender({
		data: { ...data, entry, session: { did: 'did:plc:cat', handle: 'cat.example.net' } }
	});
	await expect.element(screen.getByText('Hidden by safety settings')).toBeVisible();
	late.resolve(Response.json(safety));
	await new Promise(requestAnimationFrame);
	await expect.element(article).not.toBeInTheDocument();
	await expect.element(show).not.toBeInTheDocument();
});
