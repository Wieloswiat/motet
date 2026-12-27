import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { storePostAttempt } from '#lib/member-play/post.js';
import type { Place } from '#lib/member-play/api.js';
import MemberPage from './+page.svelte';
import type { PageProps } from './$types';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const other = { did: 'did:plc:cccccccccccccccccccccccc', handle: 'other.example.test' };
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const id = crypto.randomUUID();
const title = 'The flooded road';

const overview = {
	actor,
	world,
	owner: false,
	archived: false,
	details: { displayName: 'Lost islands', joinPolicy: 'invite' }
};

const props: PageProps = {
	params: {},
	form: null,
	data: {
		canManageInvites: false,
		playerDomain: null,
		memberPlayEnabled: true,
		session: { did: actor, handle: 'reader.example.test' },
		memberPlay: 'available',
		pending: null,
		tableAvailable: true,
		progressAvailable: true,
		postingAvailable: false
	}
};

function reader() {
	return render(MemberPage, {
		...props,
		data: { ...props.data, pending: { id, purpose: 'read', status: 'ready' } }
	});
}

const writerData: PageProps['data'] = {
	...props.data,
	postingAvailable: true,
	draftAvailable: true,
	pending: { id, purpose: 'post', status: 'ready' }
};

async function openWriter() {
	const screen = await render(MemberPage, { ...props, data: writerData });
	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toBeVisible();

	return screen;
}

function page(body: string, place: Place, more = false) {
	return Response.json({
		title,
		places: [{ kind: 'post', register: 'in-character', author: actor, body, place }],
		next: more ? place : undefined
	});
}

// Turn, safety and World checks can finish in any order beside a page read.
function respond(replies: {
	memberOverview?: (Response | Promise<Response>)[];
	readMemberScene?: Response[];
	memberProgress?: (Response | Promise<Response>)[];
	memberSceneDirectory?: (Response | Promise<Response>)[];
	memberSceneContinuation?: Response[];
	memberDraft?: Response[];
	submitMembersPost?: Response[];
	memberTurn?: Promise<Response>;
	memberLore?: (Response | Promise<Response>)[];
	memberAway?: (Response | Promise<Response>)[];
}) {
	const requests: { method: string; body: object }[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input === '/oauth/players') return Response.json([]);
		const method = input.replace('/xrpc/at.motet.pilot.', '');
		const request = new Request(new URL(input, location.origin), init);
		const body: { id?: string } = await request.json();
		requests.push({ method, body });

		switch (method) {
			case 'moderationSafety':
				return Response.json({
					revision: 'first',
					content: 'show',
					spoilers: 'warn',
					words: [],
					muted: [],
					blocked: []
				});
			case 'memberTurn':
				return (
					replies.memberTurn ??
					Response.json({
						id: body.id,
						sceneCid: 'scene',
						revision: 'one',
						canPass: false,
						canAssign: false
					})
				);
			case 'membership':
				return Response.json({ status: 'member', membersOnly: true });
			case 'memberOverview':
				return replies.memberOverview?.shift() ?? Response.json(overview);
			case 'memberSceneContinuation':
			case 'submitMembersPost':
			case 'memberDraft':
			case 'memberLore':
			case 'memberAway':
			case 'memberSceneDirectory':
			case 'readMemberScene':
			case 'memberProgress':
				return replies[method]?.shift() ?? Response.error();
			default:
				return Response.error();
		}
	});

	return (method: string) =>
		requests.flatMap((call) => (call.method === method ? [call.body] : []));
}

afterEach(() => {
	storePostAttempt(actor, null);
	vi.unstubAllGlobals();
});

const first = { epoch: 1, seq: 15 };
const bookmark = { epoch: 2, seq: 1 };
const resumed = { epoch: 2, seq: 2 };

// A saved place can skip whole pages. Replaying cached prose on Back would restore a withdrawn post.
it('resumes after the saved place and rereads previous and first pages without advancing it', async () => {
	const requests = respond({
		readMemberScene: [
			page('The tide rises', first, true),
			page('An empty boat', resumed, true),
			page('We reach land', { epoch: 2, seq: 3 }),
			Response.json({ title, places: [{ kind: 'withheld', place: resumed }], next: resumed }),
			page('The tide rises', first, true)
		],
		memberProgress: Array.from({ length: 5 }, () => Response.json({ id, bookmark }))
	});

	const screen = await reader();
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('View scene').click();
	await expect.element(screen.getByText('The tide rises')).toBeVisible();
	await button('Continue from saved place').click();
	await expect.element(screen.getByText('An empty boat')).toBeVisible();
	await expect.element(screen.getByText('Unread', { exact: true })).toBeVisible();
	await button('Next page').click();
	await expect.element(screen.getByText('We reach land')).toBeVisible();
	await button('Previous page').click();
	await expect.element(screen.getByText('Post unavailable.')).toBeVisible();
	await expect.element(screen.getByText('An empty boat')).not.toBeInTheDocument();
	await button('First page').click();
	await expect.element(screen.getByText('The tide rises')).toBeVisible();
	await expect.element(button('Previous page')).not.toBeInTheDocument();
	expect(requests('readMemberScene')).toEqual([
		{ id },
		{ id, after: bookmark },
		{ id, after: resumed },
		{ id, after: bookmark },
		{ id }
	]);
	expect(requests('memberProgress')).toEqual(Array(5).fill({ actor, id, action: 'status' }));
});

// A successful page read is not permission to display it after the progress check refuses access.
it('withdraws both pages and the World when a late reading status rejects the choice', async () => {
	const late = Promise.withResolvers<Response>();

	const requests = respond({
		readMemberScene: [page('Before the storm', first, true), page('After the storm', resumed)],
		memberProgress: [Response.json({ id, bookmark }), late.promise]
	});

	const screen = await reader();
	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByText('Before the storm')).toBeVisible();
	await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
	await screen.getByRole('button', { name: 'Continue from saved place' }).click();
	await expect.poll(() => requests('memberProgress')).toHaveLength(2);
	await expect.element(screen.getByText('After the storm')).not.toBeInTheDocument();
	late.resolve(Response.json({ error: 'Forbidden' }, { status: 403 }));
	await expect.element(screen.getByRole('textbox', { name: 'World DID' })).toBeVisible();
	await expect.element(screen.getByRole('alert')).toBeVisible();

	for (const text of [title, 'Before the storm', 'After the storm', overview.details.displayName]) {
		expect(document.body.textContent).not.toContain(text);
	}

	await expect.element(screen.getByRole('button', { name: 'View scene' })).not.toBeInTheDocument();
});

// The AppView retires the read ID when the player requests posting. A final check
// for that ID can fail even though the new posting choice is still valid.
it('keeps posting approval when the previous read choice expires during its overview', async () => {
	const late = Promise.withResolvers<Response>();
	const pending = { id, purpose: 'read', status: 'ready' } as const;
	const post = { id: crypto.randomUUID(), purpose: 'post', status: 'selected' };

	const requests = respond({
		memberOverview: [late.promise],
		readMemberScene: [page('A signal from shore', first)],
		memberProgress: [Response.json({ id })],
		memberSceneContinuation: [
			Response.json({ pending: post }),
			Response.json({ pending: { ...post, status: 'ready' } })
		]
	});

	const screen = await render(MemberPage, { ...props, data: { ...writerData, pending } });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('View scene').click();
	await button('Enable posting').click();
	await expect.element(button('Allow reading and posting')).toBeVisible();
	expect(requests('memberOverview')).toEqual([{ actor, id }]);
	late.resolve(Response.json({ error: 'NotFound' }, { status: 404 }));
	await new Promise(requestAnimationFrame);
	await button('Allow reading and posting').click();
	await expect.element(button('View scene')).toBeVisible();
	expect(requests('memberSceneContinuation')).toEqual([
		{ action: 'preparePost', ...pending },
		{ action: 'consent', ...post }
	]);
});

// A public profile does not make an older World's private scenes public. The
// lack of a private overview must not prevent a member from reading or posting.
it('keeps free play available without a private overview until the same choice loses access', async () => {
	const unsupported = () => Response.json({ error: 'NotSupported' }, { status: 501 });
	const read = { id, purpose: 'read', status: 'selected' };
	const post = { id: crypto.randomUUID(), purpose: 'post', status: 'selected' };
	const body = 'The path is open';
	const reply = 'We cross the ridge';

	const requests = respond({
		memberOverview: [
			unsupported(),
			unsupported(),
			unsupported(),
			unsupported(),
			Response.json({ error: 'Forbidden' }, { status: 403 })
		],
		memberSceneContinuation: [
			Response.json({ directory: 'sole', pending: read }),
			Response.json({ pending: { ...read, status: 'ready' } }),
			Response.json({ pending: post }),
			Response.json({ pending: { ...post, status: 'ready' } })
		],
		readMemberScene: [page(body, first), page(body, first), page(reply, resumed)],
		memberProgress: [
			Response.json({ id }),
			Response.json({ id: post.id }),
			Response.json({ id: post.id })
		],
		submitMembersPost: [Response.json({ status: 'admitted', published: true, ...resumed })]
	});

	const screen = await render(MemberPage, { ...props, data: { ...writerData, pending: null } });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const input = screen.getByRole('textbox', { name: 'World DID' });
	await input.fill(world);
	await button('Check invitations').click();
	await button('Find scenes').click();
	await button('View scene').click();
	await button('Allow scene reading').click();
	await button('View scene').click();
	await expect.element(screen.getByText(body)).toBeVisible();
	await button('Enable posting').click();
	await button('Allow reading and posting').click();
	await button('View scene').click();
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill(reply);
	await expect.element(screen.getByRole('navigation', { name: 'World' })).not.toBeInTheDocument();
	await expect.element(button('Check World access')).not.toBeInTheDocument();
	await button('Post').click();
	await button('Refresh scene').click();
	await expect.element(input).toHaveValue('');
	await expect.element(editor).not.toBeInTheDocument();

	for (const text of [title, body, reply]) expect(document.body.textContent).not.toContain(text);

	expect(requests('submitMembersPost')).toEqual([
		{
			action: 'send',
			attempt: expect.any(String),
			selection: post.id,
			register: 'in-character',
			body: reply
		}
	]);
	expect(requests('memberOverview')).toEqual([
		{ actor, world },
		{ actor, world },
		{ actor, id },
		{ actor, id: post.id },
		{ actor, id: post.id }
	]);
});

// The error code alone does not distinguish an unsupported overview from
// a refusal. A current 404 must close even a scene that was just readable.
it('withdraws private details and posts on a 404 for the current choice', async () => {
	const body = 'The tower is empty';

	const requests = respond({
		memberOverview: [
			Response.json(overview),
			Response.json({ error: 'NotSupported' }, { status: 404 })
		],
		readMemberScene: [page(body, first), page(body, first)],
		memberProgress: [Response.json({ id }), Response.json({ id })]
	});

	const screen = await reader();
	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
	await expect.element(screen.getByText(body)).toBeVisible();
	await screen.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect.element(screen.getByRole('button', { name: 'Check pending request' })).toBeVisible();

	for (const text of [title, body, overview.details.displayName]) {
		expect(document.body.textContent).not.toContain(text);
	}

	expect(requests('memberOverview')).toEqual([
		{ actor, id },
		{ actor, id }
	]);
});

// A posting choice grants draft access, not permission to publish to an archive.
// A stale live overview must not override the archive flag on either read.
it('requires consent and an explicit load to copy a saved draft in an archived World', async () => {
	const post = { id: crypto.randomUUID(), purpose: 'post', status: 'selected' };
	const archived = { title, archived: true, places: [] };
	const body = 'A letter never sent';

	const requests = respond({
		readMemberScene: [Response.json(archived), Response.json(archived)],
		memberProgress: [Response.json({ id }), Response.json({ id: post.id })],
		memberSceneContinuation: [
			Response.json({ pending: post }),
			Response.json({ pending: { ...post, status: 'ready' } })
		],
		memberDraft: [Response.json({ id: post.id, revision: crypto.randomUUID(), body })]
	});

	const pending = { id, purpose: 'read', status: 'ready' } as const;
	const screen = await render(MemberPage, { ...props, data: { ...writerData, pending } });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('View scene').click();
	await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
	await expect.element(button('Enable posting')).not.toBeInTheDocument();
	await expect.element(button('Load draft')).not.toBeInTheDocument();
	await button('Access saved draft').click();
	await expect.element(button('Allow reading and posting')).toBeVisible();
	expect(requests('memberSceneContinuation')).toEqual([{ action: 'preparePost', ...pending }]);
	await button('Allow reading and posting').click();
	await expect.element(button('View scene')).toBeVisible();
	expect(requests('memberSceneContinuation')).toEqual([
		{ action: 'preparePost', ...pending },
		{ action: 'consent', ...post }
	]);
	expect(requests('readMemberScene')).toEqual([{ id }]);
	await button('View scene').click();
	await expect.element(button('Load draft')).toBeEnabled();
	expect(requests('readMemberScene')).toEqual([{ id }, { id: post.id }]);
	expect(requests('memberDraft')).toEqual([]);
	await button('Load draft').click();
	const copy = screen.getByRole('textbox', { name: 'Saved draft text' });
	await expect.element(copy).toHaveValue(body);
	await expect.element(copy).toHaveAttribute('readonly');

	for (const name of ['Enable posting', 'Post', 'Save draft']) {
		await expect.element(button(name)).not.toBeInTheDocument();
	}

	expect(requests('memberDraft')).toEqual([{ actor, id: post.id, action: 'get' }]);
	expect(requests('submitMembersPost')).toEqual([]);
});

// The account can change between the read and the turn response. Revealing
// the draft immediately on a turn refusal would give it to the new account.
it('conceals the scene and unsent text when the pending turn check loses the account', async () => {
	const turn = Promise.withResolvers<Response>();
	const body = 'The lock is broken';

	const requests = respond({
		readMemberScene: [page(body, first)],
		memberProgress: [Response.json({ id })],
		memberTurn: turn.promise
	});

	const screen = await openWriter();
	const draft = 'We take the silver key';
	await screen.getByRole('textbox', { name: 'Write a post' }).fill(draft);
	turn.resolve(new Response(null, { status: 401 }));
	const reveal = screen.getByRole('button', { name: 'Show draft text' });
	await expect.element(reveal).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();

	for (const value of [draft, body, title, overview.details.displayName]) {
		expect(document.body.textContent).not.toContain(value);
	}

	await reveal.click();
	const copy = screen.getByRole('textbox', { name: 'Your draft text' });
	await expect.element(copy).toHaveValue(draft);
	await expect.element(copy).toHaveAttribute('readonly');
	expect(requests('submitMembersPost')).toEqual([]);
});

// Keeping the editor mounted must neither reveal a page after sign-out nor
// mistake an overview for authority to recover the writer's only copy.
it('retains a refused Lore edit until the same member rechecks both World and Lore', async () => {
	const library = { actor, world, pages: [], canEdit: true };
	const check = Promise.withResolvers<Response>();

	const requests = respond({
		memberLore: [Response.json(library), new Response(null, { status: 401 }), check.promise]
	});

	const screen = await render(MemberPage, props);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await button('Check invitations').click();
	await button('Lore').click();
	await button('New page').click();
	await screen.getByRole('textbox', { name: 'Title' }).fill('Tunnels');
	const text = screen.getByRole('textbox', { name: 'Page text' });
	const secret = 'Meet under the wharf';
	await text.fill(secret);
	await button('Save page').click();
	await expect.element(button('Check World access')).toBeVisible();
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(text).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain(secret);
	expect(document.body.textContent).not.toContain(overview.details.displayName);
	expect(requests('memberLore')).toHaveLength(2);
	await button('Check World access').click();
	await expect.poll(() => requests('memberLore')).toHaveLength(3);
	await expect.element(text).not.toBeInTheDocument();
	check.resolve(Response.json(library));
	await expect.element(text).toHaveValue(secret);
	await expect.element(text).toBeDisabled();
	await expect.element(button('Retry same change')).toBeVisible();
	expect(requests('memberOverview')).toEqual([
		{ actor, world },
		{ actor, world }
	]);
	expect(requests('memberLore').at(-1)).toEqual({ actor, world, action: 'list' });
	window.dispatchEvent(new Event('motet:leaving-account'));
	await expect.element(text).not.toBeInTheDocument();
	await expect.element(button('Check World access')).not.toBeInTheDocument();
});

// The list shows other members’ notes. Resuming the writer’s draft must not
// reload the list, even if a stale response arrives during an account switch.
it('rechecks a private Away draft without reopening the roster for another account', async () => {
	const own = { world, revision: 'one', own: { did: actor, note: 'Away from home' } };
	const late = Promise.withResolvers<Response>();

	const requests = respond({
		memberAway: [
			Response.json(own),
			Response.json({ world, revision: 'one', entries: [{ did: other.did, note: 'Travelling' }] }),
			Response.json(own),
			late.promise
		]
	});

	const screen = await render(MemberPage, props);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await button('Check invitations').click();
	await button('Away').click();
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	const text = 'Going to the lighthouse';
	await note.fill(text);
	await button('Show away players').click();
	await expect.element(screen.getByText('Travelling')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(note).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('Travelling');
	await button('Check World access').click();
	await expect.element(note).toHaveValue(text);
	await expect.element(button('Show away players')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	await button('Check World access').click();
	await expect.poll(() => requests('memberAway')).toHaveLength(4);
	await screen.rerender({ data: { ...props.data, session: other } });
	late.resolve(Response.json(own));
	await new Promise(requestAnimationFrame);
	await expect.element(note).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('Travelling');
	const status = { actor, world, action: 'status' };
	expect(requests('memberAway')).toEqual([
		status,
		{ actor, world, action: 'list' },
		status,
		status
	]);
});

// A proxy may refuse a mark without an XRPC error code. Keeping the last successful
// read would expose the scene and allow another request with the refused choice.
it('withdraws the World, prose and posting actions when a mark returns a bare 403', async () => {
	const body = 'An intercepted message';

	const requests = respond({
		readMemberScene: [page(body, first)],
		memberProgress: [Response.json({ id }), new Response(null, { status: 403 })]
	});

	const screen = await openWriter();
	const mark = screen.getByRole('button', { name: /Mark as read/ });
	await expect.element(screen.getByText(body)).toBeVisible();
	await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
	await mark.click();
	await expect.element(screen.getByRole('textbox', { name: 'World DID' })).toHaveValue('');
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(mark).not.toBeInTheDocument();
	await expect.element(screen.getByRole('navigation', { name: 'World' })).not.toBeInTheDocument();

	for (const text of [title, body, overview.details.displayName]) {
		expect(document.body.textContent).not.toContain(text);
	}

	for (const name of ['View scene', 'Refresh', 'Post', 'Load draft', 'Save draft']) {
		await expect.element(screen.getByRole('button', { name, exact: true })).not.toBeInTheDocument();
	}

	expect(requests('memberProgress')).toEqual([
		{ actor, id, action: 'status' },
		{ actor, id, action: 'mark', place: first }
	]);
	expect(requests('readMemberScene')).toEqual([{ id }]);
	expect(requests('submitMembersPost')).toEqual([]);
});

// Proxies can omit the XRPC code. A composer forwarding just RequestFailed
// would leave the last authorized page visible and the draft sendable.
it.each([
	{ action: 'Save draft', method: 'memberDraft', status: 403 },
	{ action: 'Post', method: 'submitMembersPost', status: 404 }
])(
	'withdraws the scene on a bare $status from $action but keeps the writer’s text',
	async ({ action, method, status }) => {
		const body = 'A message from the pilot';

		const requests = respond({
			readMemberScene: [page(body, first)],
			memberProgress: [Response.json({ id })],
			[method]: [new Response(null, { status })]
		});

		const screen = await openWriter();
		const text = 'We should turn back';
		await screen.getByRole('textbox', { name: 'Write a post' }).fill(text);
		await screen.getByRole('button', { name: action, exact: true }).click();
		const copy = screen.getByRole('textbox', { name: 'Your draft text' });
		await expect.element(copy).toHaveValue(text);
		await expect.element(copy).toHaveAttribute('readonly');
		await expect
			.element(screen.getByRole('button', { name: 'Post', exact: true }))
			.not.toBeInTheDocument();

		for (const value of [title, body, overview.details.displayName]) {
			expect(document.body.textContent).not.toContain(value);
		}

		expect(requests(method)).toHaveLength(1);
		expect(requests('readMemberScene')).toEqual([{ id }]);
	}
);

// Comparing objects would drop edits on refresh. Comparing only the choice ID
// would let another account inherit the open scene.
it('keeps unsent text editable across a refresh only for the same player', async () => {
	const requests = respond({
		readMemberScene: [page('The boat returns', first)],
		memberProgress: [Response.json({ id })]
	});

	const screen = await openWriter();
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const text = 'We meet at the dock';
	await editor.fill(text);
	await screen.rerender({ data: structuredClone(writerData) });
	await expect.element(editor).toHaveValue(text);
	await editor.fill(`${text} at dusk`);
	await expect.element(editor).toHaveValue(`${text} at dusk`);
	await expect.element(screen.getByRole('button', { name: 'Post', exact: true })).toBeEnabled();

	await screen.rerender({ data: { ...writerData, session: other } });
	await expect.element(editor).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('textbox', { name: 'Your draft text' }))
		.not.toBeInTheDocument();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	expect(requests('memberDraft')).toEqual([]);
	expect(requests('submitMembersPost')).toEqual([]);
});

// The send shortcut submits the form even when its button is disabled. Neither it nor a
// draft action can use the scene's refresh slot while a mark occupies it.
it('allows typing but holds sends and draft actions until a reading mark finishes', async () => {
	const mark = Promise.withResolvers<Response>();

	const requests = respond({
		readMemberScene: [page('The road clears', first)],
		memberProgress: [Response.json({ id }), mark.promise]
	});

	const screen = await openWriter();
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await screen.getByRole('button', { name: /Mark as read/ }).click();
	await expect.poll(() => requests('memberProgress')).toHaveLength(2);
	const actions = ['Post', 'Load draft', 'Save draft'];
	const text = 'We can cross now';
	await editor.fill(text);
	await userEvent.keyboard('{Control>}{Enter}{/Control}');

	for (const name of actions) await expect.element(button(name)).toBeDisabled();

	mark.resolve(Response.json({ id, bookmark: first }));
	await expect.element(editor).toHaveValue(text);

	for (const name of actions) await expect.element(button(name)).toBeEnabled();

	expect(requests('memberDraft')).toEqual([]);
	expect(requests('submitMembersPost')).toEqual([]);
});

// Even a successful overview must not bring back navigation or the name after the player moves on.
it.each(['World', 'account'])(
	'ignores a delayed overview after leaving the %s',
	async (leaving) => {
		const late = Promise.withResolvers<Response>();
		const requests = respond({ memberOverview: [late.promise] });
		const screen = await render(MemberPage, props);
		const input = screen.getByRole('textbox', { name: 'World DID' });
		await input.fill(world);
		await screen.getByRole('button', { name: 'Check invitations' }).click();
		await expect.poll(() => requests('memberOverview')).toEqual([{ actor, world }]);

		if (leaving === 'World') {
			await screen.getByRole('button', { name: 'Back to member access' }).click();
		} else {
			await screen.rerender({ data: { ...props.data, session: other } });
		}

		await expect.element(input).toHaveValue('');
		late.resolve(Response.json(overview));
		await new Promise(requestAnimationFrame);
		await expect.element(input).toHaveValue('');
		await expect.element(screen.getByText(overview.details.displayName)).not.toBeInTheDocument();
		await expect.element(screen.getByRole('navigation', { name: 'World' })).not.toBeInTheDocument();
	}
);

async function browseScenes() {
	const screen = await render(MemberPage, props);
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check member access' }).click();
	await screen.getByRole('button', { name: 'Browse all scenes' }).click();

	return screen;
}

// Only selection can occupy the browser's one request slot. Losing the response
// must not start a second selection or send the player straight into approval.
it('offers a pending check only after a selection may have reached the World', async () => {
	const choice = 'c'.repeat(64);

	const requests = respond({
		memberSceneContinuation: [Response.json({ directory: 'multiple' })],
		memberSceneDirectory: [
			new Response(null, { status: 503 }),
			Response.json({ choices: [{ code: 'CCCCCCCCCC', choice }] }),
			new Response(null, { status: 502 })
		]
	});

	const screen = await browseScenes();
	const check = screen.getByRole('button', { name: 'Check pending request' });
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/load the scene directory/);
	await expect.element(check).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Browse all scenes' }).click();
	await screen.getByRole('button', { name: /Unnamed scene.*CCCCCCCCCC/ }).click();
	await expect.element(check).toBeEnabled();
	await expect.element(screen.getByRole('button', { name: 'View scene' })).not.toBeInTheDocument();
	expect(requests('memberSceneDirectory')).toEqual([
		{ actor, world, action: 'list' },
		{ actor, world, action: 'list' },
		{ actor, world, action: 'select', choice }
	]);
	expect(requests('memberSceneContinuation')).toEqual([{ action: 'selectRoster', world }]);
	expect(requests('readMemberScene')).toEqual([]);
});

// The server may finish a selection after the tab hides. A late reply must not reopen
// the scene, and a later account refresh must not retarget the player's cancellation.
it('checks an interrupted scene selection explicitly and cancels only the displayed request', async () => {
	const choice = 'c'.repeat(64);
	const late = Promise.withResolvers<Response>();

	const requests = respond({
		memberSceneContinuation: [
			Response.json({ directory: 'multiple' }),
			Response.json({ error: 'NotFound' }, { status: 404 })
		],
		memberSceneDirectory: [
			Response.json({ choices: [{ code: 'CCCCCCCCCC', choice }] }),
			late.promise
		]
	});

	const screen = await browseScenes();
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await screen.getByRole('button', { name: /Unnamed scene.*CCCCCCCCCC/ }).click();
	await expect.poll(() => requests('memberSceneDirectory')).toHaveLength(2);

	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	const interrupted = { id: crypto.randomUUID(), purpose: 'read', status: 'selected' };
	late.resolve(Response.json({ pending: interrupted }));
	await new Promise(requestAnimationFrame);

	const displayed = { id, purpose: 'read', status: 'authorizing' } as const;
	await screen.rerender({ data: { ...props.data, pending: displayed } });
	await expect.element(button('Check pending request')).toBeEnabled();
	await expect.element(button('View scene')).not.toBeInTheDocument();
	await expect.element(button('Cancel request')).not.toBeInTheDocument();
	await button('Check pending request').click();
	await expect.element(button('Check approval')).toBeVisible();

	const replacement = { id: crypto.randomUUID(), purpose: 'read', status: 'ready' } as const;
	await screen.rerender({ data: { ...props.data, pending: replacement } });
	await expect.element(button('Check approval')).toBeVisible();
	await button('Cancel request').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/no longer available/);
	expect(requests('memberSceneDirectory')).toEqual([
		{ actor, world, action: 'list' },
		{ actor, world, action: 'select', choice }
	]);
	expect(requests('memberSceneContinuation')).toEqual([
		{ action: 'selectRoster', world },
		{ action: 'cancel', ...displayed }
	]);
	expect(requests('readMemberScene')).toEqual([]);
	expect(requests('memberProgress')).toEqual([]);
});

// A sparse page is not the end. Selecting on the next page must use its incoming cursor, not its successor.
it('selects an unnamed scene on a later page without starting consent or reading it', async () => {
	const choice = 'c'.repeat(64);
	const cursor = 'second-page';

	const requests = respond({
		memberSceneContinuation: [Response.json({ directory: 'multiple' })],
		memberSceneDirectory: [
			Response.json({ choices: [], cursor }),
			Response.json({
				choices: [
					{ code: 'AAAAAAAAAA', choice: 'a'.repeat(64) },
					{ code: 'CCCCCCCCCC', choice }
				],
				cursor: 'third-page'
			}),
			Response.json({ pending: { id, purpose: 'read', status: 'selected' } })
		]
	});

	const screen = await browseScenes();
	await screen.getByRole('button', { name: 'More scenes' }).click();
	await screen.getByRole('button', { name: /Unnamed scene.*CCCCCCCCCC/ }).click();
	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByRole('button', { name: 'Allow scene reading' })).toBeVisible();
	expect(requests('memberSceneDirectory')).toEqual([
		{ actor, world, action: 'list' },
		{ actor, world, action: 'list', cursor },
		{ actor, world, action: 'select', cursor, choice }
	]);
	expect(requests('memberSceneContinuation')).toEqual([{ action: 'selectRoster', world }]);
	expect(requests('readMemberScene')).toEqual([]);
	expect(requests('memberProgress')).toEqual([]);
});
