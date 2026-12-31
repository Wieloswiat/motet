import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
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

function respond(
	settings: () => Response | Promise<Response>,
	labels: object[] = [],
	submit?: (op: string, signal: AbortSignal) => Response | Promise<Response>
) {
	const requests: { input: string; actor: string | null; body: object }[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		const body: { op?: string } = await request.json();
		requests.push({ input, actor: request.headers.get('X-Motet-Account'), body });

		if (input === '/xrpc/at.motet.pilot.moderation' && submit && body.op)
			return submit(body.op, request.signal);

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
		actor,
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

// A revealed warning is not permission to load the private NPC name. Nor may
// a character chosen by a blocked owner replace an ordinary player's byline.
it('keeps the player as author and hides scene tools across warnings and blocks', async () => {
	const owner = 'did:web:owner.test';
	const requests = respond(() => Response.json({ ...safety, muted: [muted], blocked: [blocked] }));

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'The harbour',
			places: [
				{ author, npcAuthor: owner, npcName: 'Keeper', body: 'Open.' },
				{ author, npcAuthor: blocked, npcName: 'Harbourmaster', body: 'Next.' },
				{ author: muted, npcAuthor: owner, npcName: 'Visitor', body: 'Hello!' }
			].map((post, seq) => ({
				...post,
				kind: 'post' as const,
				register: 'in-character' as const,
				place: { epoch: 1, seq },
				answeredRoll: true as const,
				roll: { count: 1, sides: 6, modifier: 0, faces: [4], total: 4 }
			}))
		}
	});

	await expect.element(screen.getByText('Keeper')).toBeVisible();
	await expect.element(screen.getByText('NPC')).toBeVisible();
	await expect.element(screen.getByText('Next.')).toBeVisible();
	await expect.element(screen.getByText('Harbourmaster')).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Show', exact: true }).click();
	await expect.element(screen.getByText('Hello!')).toBeVisible();
	await expect.element(screen.getByText('Visitor')).not.toBeInTheDocument();
	expect(screen.getByRole('figure', { name: 'Requested roll' }).elements()).toHaveLength(2);
	expect(JSON.stringify(requests)).not.toContain(owner);
});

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

const reportScene = {
	title: 'The last watch',
	places: [
		{ ...mixed.places[0], npcName: 'The Warden', npcAuthor: 'did:web:owner.test' },
		...mixed.places.slice(1),
		{ ...mixed.places[0], author: actor, place: { epoch: 1, seq: 4 } },
		{ kind: 'withheld' as const, place: { epoch: 1, seq: 5 } }
	]
};

const reportSettings = { ...safety, words: ['spiders'], muted: [muted], blocked: [blocked] };
const report = page.getByRole('button', { name: 'Report account' });
const dialog = page.getByRole('dialog');
const send = dialog.getByRole('button', { name: 'Send report' });
const consent = dialog.getByRole('checkbox', { name: 'Send only to Motet moderation' });
const note = dialog.getByRole('textbox');
const reason = dialog.getByRole('radio', { name: /Harassment/ });

function receipt(op: string) {
	return Response.json({
		op,
		reports: [
			{ id: crypto.randomUUID(), subject: author, reason: 'harassment', status: 'open', createdAt }
		]
	});
}

// A borrowed name must never target its owner, attach a private post or turn a lost
// reply into a second case. Revealing muted prose does not make it reportable.
it('reports only the current player account, with explicit disclosure and one exact retry', async () => {
	await page.viewport(375, 780);
	let attempts = 0;

	const requests = respond(
		() => Response.json(reportSettings),
		[],
		(op) => (++attempts === 1 ? Response.error() : receipt(op))
	);

	const selection = crypto.randomUUID();
	const screen = await render(MemberSceneThread, { ...props, selection, scene: reportScene });
	const show = screen.getByRole('button', { name: 'Show', exact: true });
	await show.first().click();
	await show.click();
	await expect.element(screen.getByText('A muted aside')).toBeVisible();
	await expect.element(screen.getByText('The Warden')).toBeVisible();
	expect(report.elements()).toHaveLength(1);
	await report.click();
	await expect.element(dialog).toHaveTextContent(actor);
	await expect.element(dialog).toHaveTextContent(author);
	await expect
		.element(dialog)
		.toHaveTextContent(/operator sees.*reason and note.*World owners.*No copy goes to the World/s);
	await expect
		.element(dialog)
		.toHaveTextContent(/Don’t paste private text.*won’t delete your report/s);
	await expect.element(dialog.getByRole('radio', { name: /rules/ })).not.toBeInTheDocument();
	await expect.element(note).toHaveValue('');
	const panel = dialog.element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	expect(panel.textContent).not.toMatch(/The Warden|The last watch|Rain on the river|owner.test/);
	await reason.click();
	await note.fill('Please investigate');
	await expect.element(send).toBeDisabled();
	await consent.click();
	expect(requests).toHaveLength(2);
	await send.click();
	await expect.element(note).toBeDisabled();
	await dialog.getByRole('button', { name: 'Retry report' }).click();
	await expect.element(page.getByRole('dialog', { name: 'Report sent' })).toBeVisible();
	const submissions = requests.filter(({ input }) => input === '/xrpc/at.motet.pilot.moderation');
	expect(submissions).toEqual([
		{
			input: '/xrpc/at.motet.pilot.moderation',
			actor,
			body: {
				actor,
				subject: author,
				recipient: 'motet',
				action: 'report',
				reason: 'harassment',
				note: 'Please investigate',
				op: expect.any(String)
			}
		},
		submissions[0]
	]);
	const outside = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of ['Please investigate', selection, reportScene.title, 'The Warden', author])
		expect(outside).not.toContain(value);
});

// A safety change on another device sends no browser event. Sending the note
// before checking the revision would disclose it after the author was blocked.
it('drops a pending account report when the reader’s filters have changed elsewhere', async () => {
	let settings = reportSettings;
	const requests = respond(() => Response.json(settings));
	await render(MemberSceneThread, { ...props, selection: crypto.randomUUID(), scene: reportScene });
	await report.click();
	await reason.click();
	await consent.click();
	await note.fill('Do not send');
	settings = { ...settings, revision: 'new', blocked: [author, blocked] };
	await send.click();
	await expect.element(dialog).not.toBeInTheDocument();
	await expect.element(page.getByText('The Warden')).not.toBeInTheDocument();
	expect(JSON.stringify(requests)).not.toContain('Do not send');
});

// A reused byline and place must not restore a note or an uncertain receipt
// on a different visit, even when a transport ignores cancellation.
it('discards the dialog and ignores late delivery after hiding, changing scene or losing access', async () => {
	const pending = Promise.withResolvers<Response>();
	const started = Promise.withResolvers<{ op: string; signal: AbortSignal }>();
	respond(
		() => Response.json(reportSettings),
		[],
		(op, signal) => {
			started.resolve({ op, signal });

			return pending.promise;
		}
	);

	const screen = await render(MemberSceneThread, {
		...props,
		selection: crypto.randomUUID(),
		scene: reportScene
	});

	async function start() {
		await expect.element(dialog).not.toBeInTheDocument();
		await report.click();
		await expect.element(note).toHaveValue('');
		await expect.element(consent).not.toBeChecked();
		await reason.click();
		await consent.click();
		await note.fill('For the operator');
	}

	await start();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	await start();
	await screen.rerender({ selection: crypto.randomUUID() });
	await start();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await start();
	await send.click();
	const { op, signal } = await started.promise;
	await screen.rerender({ selection: undefined });
	await expect.element(report).not.toBeInTheDocument();
	expect(signal.aborted).toBe(true);
	pending.resolve(receipt(op));
	await screen.rerender({ selection: crypto.randomUUID() });
	await start();
	await screen.rerender({ actor: muted });
	await expect.element(dialog).not.toBeInTheDocument();
	await expect.element(report).not.toBeInTheDocument();
});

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

// Counting source spans instead of posts misses split phrases; filtering the
// stream loses intervening replies and can advance the saved place by mistake.
it('steps through matching private posts in context without requests or marks on a phone', async () => {
	await page.viewport(360, 780);
	const requests = respond(() => Response.json(safety), [{ did: author, handle: 'river.test' }]);
	const onmark = vi.fn();
	const onquote = vi.fn();
	const first = mixed.places[0];
	const end = { epoch: 2, seq: 0 };
	const query = 'CAFE NOIR';

	const screen = await render(MemberSceneThread, {
		...props,
		onmark,
		onquote,
		bookmark: first.place,
		selection: crypto.randomUUID(),
		scene: {
			title: 'From the river',
			memberHistory: [{ id: '3lkpm73o53k42', name: 'Élodie', author }],
			places: [
				{ ...first, body: 'Café *noir*. Café noir.', memberCharacter: '3lkpm73o53k42' },
				{ ...mixed.places[1], body: 'Between the two' },
				{ ...first, place: end, register: 'out-of-character', body: 'At the cafe\u0301 noir.' }
			],
			next: end
		}
	});

	const open = screen.getByRole('button', { name: 'Find on this page' });
	const input = screen.getByRole('searchbox');
	const result = screen.getByRole('group', { name: 'Matching post' });
	await expect.element(screen.getByText('@river.test').first()).toBeVisible();
	await open.click();
	await expect.element(input).toHaveFocus();
	await input.fill(query);
	await expect.element(screen.getByText('2 posts on this page')).toBeVisible();
	await userEvent.keyboard('{Enter}');
	await expect.element(result.getByRole('button', { name: 'Next match' })).toHaveFocus();
	await expect.element(result).toHaveTextContent('Post 1 of 2');
	await userEvent.keyboard('{Enter}');
	await expect.element(result).toHaveTextContent('Post 2 of 2');
	const stream = screen.getByRole('region', { name: 'Admitted posts' });
	expect(stream.element().textContent).toMatch(
		/Unread.*Between the two.*Post 2 of 2.*At the cafe/s
	);
	await result.getByRole('button', { name: 'Previous match' }).click();
	await expect.element(result).toHaveTextContent('Post 1 of 2');
	expect(stream.element().scrollWidth).toBeLessThanOrEqual(stream.element().clientWidth);
	await screen.getByRole('button', { name: 'Focus', exact: true }).click();
	await screen.getByRole('button', { name: 'Quote', exact: true }).first().click();
	expect(onquote.mock.calls).toEqual([['Café noir. Café noir.']]);
	await result.getByRole('button', { name: 'Back to find' }).click();
	await expect.element(input).toHaveFocus();
	await screen.getByRole('button', { name: 'Clear' }).click();
	await expect.element(input).toHaveValue('');
	await expect.element(result).not.toBeInTheDocument();
	await input.fill('elodie');
	await expect.element(screen.getByText('1 post on this page')).toBeVisible();
	await input.fill('@RIVER');
	await expect.element(screen.getByText('3 posts on this page')).toBeVisible();
	await screen.getByRole('button', { name: 'Out of character' }).click();
	await expect.element(input).not.toBeInTheDocument();
	await open.click();
	await expect.element(input).toHaveValue('');
	await input.fill(query);
	await expect.element(screen.getByText('1 post on this page')).toBeVisible();
	expect(
		JSON.stringify([location.href, history.state, localStorage, sessionStorage])
	).not.toContain(query);
	await userEvent.keyboard('{Escape}');
	await expect.element(open).toHaveFocus();
	expect(requests).toHaveLength(2);
	expect(props.onpage).not.toHaveBeenCalled();
	expect(onmark).not.toHaveBeenCalled();
});

// A DOM search would now match revealed warnings, the hidden DID, raw source
// and unavailable placeholders. A page-wide index would also count blocked posts.
it('never finds a muted or blocked passage or byline even after a one-time reveal', async () => {
	respond(
		() =>
			Response.json({ ...safety, words: ['black spiders'], muted: [muted], blocked: [blocked] }),
		[
			{ did: muted, handle: 'silent.test' },
			{ did: blocked, handle: 'absent.test' }
		]
	);

	const scene = {
		...mixed,
		places: [
			{ ...mixed.places[0], body: 'A *river*' },
			{ ...mixed.places[1], body: 'Black _spiders_' },
			...mixed.places.slice(2),
			{ kind: 'withheld' as const, place: { epoch: 1, seq: 4 } }
		]
	};

	const screen = await render(MemberSceneThread, {
		...props,
		selection: crypto.randomUUID(),
		scene
	});

	const show = screen.getByRole('button', { name: 'Show', exact: true });
	await show.first().click();
	await show.click();
	await expect.element(screen.getByText('A muted aside')).toBeVisible();
	await expect.element(screen.getByText('spiders')).toBeVisible();
	await screen.getByRole('button', { name: 'Find on this page' }).click();
	const input = screen.getByRole('searchbox');
	await input.fill('river');
	await expect.element(screen.getByText('1 post on this page')).toBeVisible();

	for (const hidden of [
		'spiders',
		'muted aside',
		'silent.test',
		'blocked passage',
		'Hidden role',
		'absent.test',
		author,
		author.slice(-6),
		'*river*',
		'unavailable',
		mixed.title
	]) {
		await input.fill(hidden);
		await expect.element(screen.getByText('0 posts on this page')).toBeVisible();
		await expect.element(screen.getByRole('button', { name: 'Next match' })).toBeDisabled();
	}
});

// A retained field or index would let a second visit recover another choice's query.
it('discards the query and selected post on safety, scene, page, visibility or account change', async () => {
	const words: string[] = [];
	const settings = { ...safety, words };
	respond(() => Response.json(settings));

	const screen = await render(MemberSceneThread, {
		...props,
		selection: crypto.randomUUID(),
		scene: mixed
	});

	const open = screen.getByRole('button', { name: 'Find on this page' });
	const input = screen.getByRole('searchbox');
	const result = screen.getByRole('group', { name: 'Matching post' });

	async function findAgain() {
		await open.click();
		await expect.element(input).toHaveValue('');
		await expect.element(result).not.toBeInTheDocument();
		await input.fill('river');
		await userEvent.keyboard('{Enter}');
		await expect.element(result).toBeVisible();
	}

	await findAgain();
	await screen.rerender({ selection: crypto.randomUUID() });
	await findAgain();
	await screen.rerender({ scene: { ...mixed, title: 'The other page' } });
	await findAgain();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	await findAgain();
	settings.words.push('rain');
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(result).not.toBeInTheDocument();
	await open.click();
	await expect.element(input).toHaveValue('');
	await input.fill('river');
	await expect.element(screen.getByText('0 posts on this page')).toBeVisible();
	await screen.rerender({ actor: muted });
	await expect.element(input).not.toBeInTheDocument();
	await expect.element(open).not.toBeInTheDocument();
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
