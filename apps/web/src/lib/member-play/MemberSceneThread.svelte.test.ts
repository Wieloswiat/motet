import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberSceneThread from './MemberSceneThread.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const author = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const createdAt = '2026-12-24T11:23:00.123456Z';

const props = {
	actor,
	laterPage: false,
	busy: false,
	onback: vi.fn(),
	onpage: vi.fn(async () => {})
};

const safety = {
	revision: 'first',
	content: 'show',
	spoilers: 'warn',
	words: [],
	muted: [],
	blocked: []
};

function respond(settings: () => Response | Promise<Response>, labels: object[] = []) {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push({
			input,
			actor: request.headers.get('X-Motet-Account'),
			body: await request.json()
		});

		return input === '/oauth/players' ? Response.json(labels) : settings();
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// A pressed chip alone would miss styles that force both lanes to remain visible.
it('shows only the chosen lane and restores both without another scene read', async () => {
	respond(() => Response.json(safety));

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'Two voices',
			places: [
				{
					kind: 'post',
					author,
					register: 'in-character',
					body: 'In the forest',
					place: { epoch: 1, seq: 0 }
				},
				{
					kind: 'post',
					author,
					register: 'out-of-character',
					body: 'Before next week',
					place: { epoch: 1, seq: 1 }
				}
			]
		}
	});

	const story = screen.getByText('In the forest');
	const aside = screen.getByText('Before next week');
	await screen.getByRole('button', { name: 'In character' }).click();
	await expect.element(story).toBeVisible();
	await expect.element(aside).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Out of character' }).click();
	await expect.element(aside).toBeVisible();
	await expect.element(story).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'All' }).click();
	await expect.element(story).toBeVisible();
	await expect.element(aside).toBeVisible();
	expect(props.onpage).not.toHaveBeenCalled();
});

// A reader must not send prose, the title or any scene IDs to a handle resolver.
// A handle is a hint, not a substitute for checking the author's exact identity.
it('labels only visible posts locally and keeps the pinned author inspectable', async () => {
	const requests = respond(() => Response.json(safety), [{ did: author, handle: 'river.test' }]);

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'A private scene',
			memberRoles: [{ id: '3lkpm73o53k42', name: 'Birch', author }],
			places: [
				{
					kind: 'post',
					author,
					createdAt,
					memberCharacter: '3lkpm73o53k42',
					register: 'in-character',
					body: 'A private passage',
					place: { epoch: 1, seq: 0 }
				},
				{ kind: 'withheld', place: { epoch: 1, seq: 1 } }
			]
		}
	});

	await expect.element(screen.getByText('Birch')).toBeVisible();
	const byline = screen.getByText('@river.test');
	await expect.element(byline).toBeVisible();
	expect(requests).toHaveLength(2);
	expect(requests).toContainEqual({
		input: '/oauth/players',
		actor,
		body: { action: 'labels', dids: [author] }
	});
	expect(requests).toContainEqual({
		input: '/xrpc/at.motet.pilot.moderationSafety',
		actor: null,
		body: { actor, action: 'get' }
	});
	await byline.click();
	await expect.element(screen.getByText(author)).toBeVisible();
	const time = screen.getByRole('article').element().querySelector('time');
	expect(time?.dateTime).toBe(createdAt);
	await expect.element(screen.getByText('Post unavailable.')).toBeVisible();
});

const muted = 'did:plc:cccccccccccccccccccccccc';
const blocked = 'did:plc:dddddddddddddddddddddddd';

const mixed = {
	title: 'A private scene',
	memberRoles: [{ id: '3lkpm73o53k42', name: 'Hidden role', author: blocked }],
	places: [
		{ author, body: 'Rain on the river' },
		{ author, body: 'Spiders in the cellar' },
		{ author: muted, body: 'A muted aside' },
		{ author: blocked, memberCharacter: '3lkpm73o53k42', body: 'A blocked passage' }
	].map((post, seq) => ({
		...post,
		kind: 'post' as const,
		register: 'in-character' as const,
		place: { epoch: 1, seq }
	}))
};

// Rendering before the settings arrive, or outside the filter, would show a
// blocked player's name and words. A muted post opens only when asked.
it('withholds names and text until safety settings allow each private post', async () => {
	const settings = Promise.withResolvers<Response>();
	respond(() => settings.promise);
	const screen = await render(MemberSceneThread, { ...props, scene: mixed });
	await expect.element(screen.getByText('Checking safety settings…')).toBeVisible();

	for (const post of mixed.places) {
		expect(document.body.textContent).not.toContain(post.body);
		expect(document.body.textContent).not.toContain(post.author.slice(-6));
	}

	settings.resolve(
		Response.json({ ...safety, words: ['spiders'], muted: [muted], blocked: [blocked] })
	);
	await expect.element(screen.getByText('Rain on the river')).toBeVisible();
	await expect.element(screen.getByText('Hidden by safety settings')).toBeVisible();
	expect(screen.getByRole('article').elements()).toHaveLength(1);

	for (const secret of [
		'Spiders',
		'A muted aside',
		'A blocked passage',
		'Hidden role',
		muted.slice(-6),
		blocked
	])
		expect(document.body.textContent).not.toContain(secret);
	await screen.getByRole('button', { name: 'Show', exact: true }).last().click();
	await expect.element(screen.getByText('A muted aside')).toBeVisible();
	expect(document.body.textContent).not.toContain('Spiders');
});

// A Quote button outside SafePost could copy an unavailable place, or turn a
// one-time reveal into permission to repeat a muted player's words.
it('offers quotes only for unmuted prose on the active page', async () => {
	const settings = { ...safety, words: ['spiders'], muted: [muted], blocked: [blocked] };
	const requests = respond(() => Response.json(settings));
	const first = mixed.places[0];

	const scene = {
		...mixed,
		places: [
			{ ...first, body: 'Rain on _the river_' },
			...mixed.places.slice(1),
			{ kind: 'withheld' as const, place: { epoch: 1, seq: 4 } },
			{ ...first, body: '  _\u200b_ ', place: { epoch: 1, seq: 5 } },
			{ ...first, body: '\u200b\nThe next line', place: { epoch: 1, seq: 6 } }
		]
	};

	const onquote = vi.fn();

	const screen = await render(MemberSceneThread, {
		...props,
		scene,
		selection: crypto.randomUUID(),
		onquote
	});

	const quote = screen.getByRole('button', { name: 'Quote', exact: true });
	await expect.element(quote).toBeVisible();
	const show = screen.getByRole('button', { name: 'Show', exact: true });
	await show.first().click();
	await show.click();
	await expect.element(screen.getByText('A muted aside')).toBeVisible();
	await expect.element(screen.getByText('Spiders in the cellar')).toBeVisible();
	const river = screen.getByRole('article').first();
	await river.getByRole('button', { name: 'Show source' }).click();
	await expect.element(river.getByText('Rain on _the river_')).toBeVisible();
	await expect.element(quote).not.toBeInTheDocument();
	await river.getByRole('button', { name: 'Show formatting' }).click();
	await quote.click();
	expect(onquote.mock.calls).toEqual([['Rain on the river']]);
	expect(requests).toHaveLength(2);

	await screen.rerender({ busy: true });
	await expect.element(quote).not.toBeInTheDocument();
	await screen.rerender({ busy: false });
	await expect.element(quote).toBeVisible();
	settings.words.push('rain');
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(quote).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('article').filter({ hasText: 'Rain on the river' }))
		.not.toBeInTheDocument();
});

// Treating an outage as empty settings would show every post the reader filtered.
it('keeps private posts closed while safety settings are unavailable', async () => {
	let available = false;
	respond(() => (available ? Response.json(safety) : new Response(null, { status: 503 })));
	const screen = await render(MemberSceneThread, { ...props, scene: mixed });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('A blocked passage');
	available = true;
	await screen.getByRole('button', { name: 'Try again' }).click();
	await expect.element(screen.getByText('Rain on the river')).toBeVisible();
});

// A word can span emphasis marks. Hiding only the body would still leak the
// speaker and the roll, or let a Focus change open the post without consent.
it('checks the displayed phrase and keeps the whole post closed until revealed', async () => {
	respond(
		() => Response.json({ ...safety, words: ['black spiders'] }),
		[{ did: author, handle: 'river.test' }]
	);

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'The cellar',
			memberRoles: [{ id: '3lkpm73o53k42', name: 'Birch', author }],
			places: [
				{
					kind: 'post',
					author,
					memberCharacter: '3lkpm73o53k42',
					register: 'in-character',
					body: 'Black *spiders* in the corner.',
					roll: { count: 1, sides: 6, modifier: 0, faces: [3], total: 3 },
					place: { epoch: 1, seq: 0 }
				}
			]
		}
	});

	await expect.element(screen.getByText('Muted word')).toBeVisible();
	await screen.getByRole('button', { name: 'Focus' }).click();

	for (const secret of ['spiders', 'Birch', 'river.test', 'World roll'])
		expect(document.body.textContent).not.toContain(secret);

	await screen.getByRole('button', { name: 'Show', exact: true }).click();
	await expect.element(screen.getByText('Birch')).toBeVisible();
	await expect.element(screen.getByText('@river.test')).toBeVisible();
	await expect.element(screen.getByRole('figure', { name: 'World roll' })).toBeVisible();
	expect(screen.getByRole('article').element().textContent).toContain(
		'Black spiders in the corner.'
	);
	await screen.getByRole('button', { name: 'Hide', exact: true }).click();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
});

// A fresh safety check as a different player cannot authorize the old player's page.
it('drops the open scene instead of looking up its authors for a replacement account', async () => {
	const requests = respond(() => Response.json(safety));
	const screen = await render(MemberSceneThread, { ...props, scene: mixed });
	await expect.element(screen.getByText('Rain on the river')).toBeVisible();
	await screen.rerender({ actor: muted });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(document.body.textContent).not.toContain(mixed.title);
	expect(document.body.textContent).not.toContain('Rain on the river');
	expect(requests).not.toContainEqual(expect.objectContaining({ actor: muted }));
});

// A reset sequence number must not bury unread posts. Filtering out a lane
// or jumping down the page must not move the saved place past skipped posts.
it('marks through the exact page end only on request with both lanes visible', async () => {
	respond(() => Response.json(safety));
	const onmark = vi.fn();
	const bookmark = { epoch: 1, seq: 12 };
	const end = { epoch: 2, seq: 1 };

	const screen = await render(MemberSceneThread, {
		...props,
		bookmark,
		onmark,
		scene: {
			title: 'Across the river',
			places: [
				{ kind: 'post', author, body: 'Old news', register: 'in-character', place: bookmark },
				{
					kind: 'post',
					author,
					body: 'New chapter',
					register: 'in-character',
					place: { epoch: 2, seq: 0 }
				},
				{ kind: 'post', author, body: 'A new aside', register: 'out-of-character', place: end }
			]
		}
	});

	await screen.getByRole('button', { name: 'Jump to unread' }).click();
	await expect.element(screen.getByText('Unread', { exact: true })).toHaveFocus();
	const text = screen.getByRole('region', { name: 'Admitted posts' }).element().textContent ?? '';
	expect(text).toMatch(/Old news.*Unread.*New chapter/s);

	const mark = screen.getByRole('button', { name: /Mark as read/ });
	await screen.getByRole('button', { name: 'In character' }).click();
	await expect.element(mark).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('A new aside');
	await screen.getByRole('button', { name: 'All' }).click();
	expect(onmark).not.toHaveBeenCalled();
	await mark.click();
	expect(onmark.mock.calls).toEqual([[end]]);
	await screen.rerender({ bookmark: end });
	await expect.element(mark).not.toBeInTheDocument();
	await expect.element(screen.getByText('Unread', { exact: true })).not.toBeInTheDocument();
});
