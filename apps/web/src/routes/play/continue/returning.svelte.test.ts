import { page as app } from '$app/state';
import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { opening } from '#lib/member-play/attempt.js';
import { prepareWorld } from '#lib/member-play/handoff.js';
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
	readMemberScene?: (Response | Promise<Response>)[];
	memberProgress?: (Response | Promise<Response>)[];
	memberSceneDirectory?: (Response | Promise<Response>)[];
	memberSceneContinuation?: (Response | Promise<Response>)[];
	memberActivity?: (Response | Promise<Response>)[];
	memberSceneEdit?: Response[];
	reenterMembersWorld?: Response[];
	memberCharacters?: Response[];
	openMembersScene?: Response[];
	openAndSelectMemberScene?: Response[];
	membership?: Response[];
	playerNotes?: Response[];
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

		if (
			(method === 'memberProgress' || method === 'readMemberScene') &&
			request.headers.get('X-Motet-Account') !== actor
		)
			return new Response(null, { status: 401 });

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
				return (
					replies.membership?.shift() ?? Response.json({ status: 'member', membersOnly: true })
				);
			case 'memberOverview':
				return replies.memberOverview?.shift() ?? Response.json(overview);
			case 'reenterMembersWorld':
				if (request.headers.get('X-Motet-Account') !== actor)
					return Response.json({ error: 'Forbidden' }, { status: 403 });

				return replies.reenterMembersWorld?.shift() ?? Response.error();
			case 'playerNotes':
			case 'memberActivity':
			case 'memberSceneEdit':
			case 'memberCharacters':
			case 'openMembersScene':
			case 'openAndSelectMemberScene':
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
	opening.write(actor, null);
	storePostAttempt(actor, null);
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

const first = { epoch: 1, seq: 15 };
const bookmark = { epoch: 2, seq: 1 };
const resumed = { epoch: 2, seq: 2 };

function switchTabs() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
}

const sceneGm = { ...overview, duties: ['scenes'] };
const access = { did: world, access: 'member', sceneRead: 'membersOnly' };

async function visitOverview() {
	vi.spyOn(app, 'data', 'get').mockReturnValue({ session: { did: actor } });
	const screen = await render(MemberPage, props);
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check invitations' }).click();
	await expect.element(screen.getByRole('navigation', { name: 'World' })).toBeVisible();

	return screen;
}

// A GM desk, even one that can still list scenes, is not permission to open them.
it.each([
	{ duties: ['lore', 'moderation', 'characters'], archived: false },
	{ duties: ['scenes'], archived: true }
])('withholds scene setup for $duties when archived=$archived', async (role) => {
	const requests = respond({ memberOverview: [Response.json({ ...overview, ...role })] });
	const screen = await visitOverview();
	await expect.element(screen.getByRole('button', { name: 'GM desk' })).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Check access to open scenes' }))
		.not.toBeInTheDocument();
	expect(requests('reenterMembersWorld')).toEqual([]);
});

// A matching appointment cannot substitute for a matching World or a live consent check.
it('requires the co-GM’s own World access before setup and withdraws a refused opening', async () => {
	const requests = respond({
		memberOverview: [Response.json(sceneGm)],
		reenterMembersWorld: [
			Response.json({ ...access, did: other.did }),
			Response.json({ ...access, sceneRead: 'public' }),
			Response.json({ error: 'Forbidden' }, { status: 403 })
		]
	});

	const screen = await visitOverview();
	const check = screen.getByRole('button', { name: 'Check access to open scenes' });
	expect(requests('reenterMembersWorld')).toEqual([]);

	for (let i = 0; i < 2; i++) {
		await check.click();
		await expect.element(check).toBeEnabled();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Open a scene' }))
			.not.toBeInTheDocument();
	}

	await check.click();
	await expect.element(check).not.toBeInTheDocument();
	const reenter = screen.getByRole('button', { name: 'Check World access' });
	await expect.element(reenter).toBeVisible();
	const refresh = screen.getByRole('button', { name: 'Refresh membership' });
	await expect.element(refresh).not.toBeInTheDocument();
	expect(screen.container.innerHTML).not.toContain(world);
	await reenter.click();
	await expect.element(refresh).toBeEnabled();
	await expect.element(check).not.toBeInTheDocument();
	expect(requests('reenterMembersWorld')).toHaveLength(3);
	expect(requests('openMembersScene')).toEqual([]);
});

async function draftScene() {
	const screen = await visitOverview();
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Check access to open scenes').click();
	await button('Open a scene').click();
	const field = screen.getByRole('textbox', { name: 'Scene title' });
	await field.fill(title);

	return { screen, button, field };
}

async function reviewManualCast() {
	const draft = await draftScene();
	await draft.screen.getByRole('combobox', { name: 'Cast members (optional)' }).fill(other.did);
	await draft.button('Review scene').click();

	return draft;
}

// A character page confirms the names, not the duty. Delegates never need the owner bit.
it('opens the exact private cast for a Scenes co-GM without inviting, reading or posting', async () => {
	const role = { id: '3lkpm73o53k45', revision: '3lkpm73o53k46', author: other.did, name: 'Birch' };
	const names = { actor, world, owner: false, entries: [role] };
	const attempt = crypto.randomUUID();

	const requests = respond({
		memberOverview: Array.from({ length: 4 }, () => Response.json(sceneGm)),
		reenterMembersWorld: [Response.json(access)],
		memberCharacters: Array.from({ length: 3 }, () => Response.json(names)),
		openMembersScene: [Response.json({ attempt })],
		openAndSelectMemberScene: [
			Response.json({ opened: true, continuation: 'selected', pending: selected })
		]
	});

	const { screen, button } = await draftScene();
	await expect.element(button('Manage World')).not.toBeInTheDocument();
	await expect.element(button('Invite player')).not.toBeInTheDocument();
	await button('Choose characters').click();
	await screen.getByRole('button', { name: /^Birch/ }).click();
	switchTabs();
	await expect.element(button('Check selected characters')).toBeEnabled();
	expect(screen.container.innerHTML).not.toContain(role.author);
	await button('Check selected characters').click();
	await expect.element(button('Remove Birch')).toBeVisible();
	await button('Review scene').click();
	await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
	expect(requests('openMembersScene')).toEqual([
		{
			action: 'stage',
			world,
			title,
			cast: [role.author],
			memberCharacters: [{ id: role.id, revision: role.revision }]
		}
	]);
	expect(requests('openAndSelectMemberScene')).toEqual([]);
	await button('Open scene').click();
	await expect.element(screen.getByRole('link', { name: 'Continue to scene' })).toBeVisible();
	expect(requests('openAndSelectMemberScene')).toEqual([{ attempt }]);
	expect(requests('reenterMembersWorld')).toEqual([{ world, resume: 'play' }]);
	expect(requests('membership')).toEqual([{ actor, world, action: 'status', membersOnly: true }]);
	expect(requests('startMemberSceneConsent')).toEqual([]);
	expect(requests('memberSceneContinuation')).toEqual([]);
	expect(requests('readMemberScene')).toEqual([]);
});

// With no selected characters it is easy to skip the last access check and stage private prose.
it('conceals an interrupted co-GM opening until Scenes duty returns and the player asks for the draft', async () => {
	const requests = respond({
		memberOverview: [sceneGm, overview, sceneGm, sceneGm].map((value) => Response.json(value)),
		reenterMembersWorld: [Response.json(access)]
	});

	const { screen, button, field } = await reviewManualCast();
	await expect.element(field).not.toBeInTheDocument();
	await expect.element(button('Check cast access')).toBeDisabled();
	expect(screen.container.innerHTML).not.toContain(other.did);
	await button('Check World access').click();
	await expect.element(button('Check cast access')).toBeEnabled();
	await expect.element(field).not.toBeInTheDocument();
	await button('Check cast access').click();
	await expect.element(field).toHaveValue(title);
	await expect.element(button(`Remove ${other.did} from cast`)).toBeVisible();
	expect(requests('reenterMembersWorld')).toEqual([{ world, resume: 'play' }]);
	expect(requests('openMembersScene')).toEqual([]);
	expect(requests('memberSceneContinuation')).toEqual([]);
});

// A refusal after a lost reply says nothing about whether the original cast was accepted.
it.each([false, true])(
	'lets a Scenes co-GM revise a refused manual cast only after a conclusive first reply (lost: %s)',
	async (lost) => {
		const attempt = crypto.randomUUID();
		const conflict = Response.json({ error: 'Conflict' }, { status: 409 });

		const requests = respond({
			memberOverview: [sceneGm, sceneGm, sceneGm].map((value) => Response.json(value)),
			reenterMembersWorld: [Response.json(access)],
			openMembersScene: [Response.json({ attempt })],
			openAndSelectMemberScene: lost ? [Response.error(), conflict] : [conflict]
		});

		const { button, field } = await reviewManualCast();
		await button('Open scene').click();
		const edit = button('Stop checking and edit cast');
		const retry = button('Retry the same opening');
		await expect.element(retry).toBeEnabled();
		expect(opening.read(actor)).toBe(attempt);

		if (lost) {
			await retry.click();
			await expect.element(retry).toBeEnabled();
			await expect.element(edit).not.toBeInTheDocument();
			expect(opening.read(actor)).toBe(attempt);
			expect(requests('openAndSelectMemberScene')).toEqual([{ attempt }, { attempt }]);
		} else {
			vi.stubGlobal('confirm', () => true);
			await edit.click();
			await button('Check cast access').click();
			await expect.element(field).toHaveValue(title);
			await button(`Remove ${other.did} from cast`).click();
			expect(opening.read(actor)).toBeNull();
			expect(requests('openAndSelectMemberScene')).toEqual([{ attempt }]);
		}

		expect(requests('openMembersScene')).toEqual([
			{ action: 'stage', world, title, cast: [other.did] }
		]);
	}
);

const activity = { choice: 'c'.repeat(64), cursor: 'next-page' };
const selected = { id, purpose: 'read', status: 'selected' } as const;

// A single request slot can already hold another scene. Falling back to a World
// lookup after cancellation could select its sole scene, not the one clicked.
it('waits for cancellation before requesting the exact Activity scene and its own read consent', async () => {
	const previous = { id: crypto.randomUUID(), purpose: 'post', status: 'ready' } as const;
	const cancel = Promise.withResolvers<Response>();

	const requests = respond({
		memberActivity: [Response.json({ actor, world, pending: selected })],
		memberSceneContinuation: [
			cancel.promise,
			Response.json({ pending: { ...selected, status: 'ready' } })
		],
		readMemberScene: [page('A quiet harbour', first)],
		memberProgress: [Response.json({ id })]
	});

	prepareWorld(actor, world, activity)?.arrive();
	const screen = await render(MemberPage, { ...props, data: { ...writerData, pending: previous } });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Cancel request').click();
	await expect
		.poll(() => requests('memberSceneContinuation'))
		.toEqual([{ action: 'cancel', ...previous }]);
	expect(requests('memberActivity')).toEqual([]);
	cancel.resolve(Response.json({ pending: null }));
	await expect.element(button('Allow scene reading')).toBeEnabled();
	expect(requests('memberActivity')).toEqual([{ actor, world, action: 'select', ...activity }]);
	expect(requests('memberSceneContinuation')).toHaveLength(1);
	await button('Allow scene reading').click();
	await expect.element(button('View scene')).toBeEnabled();
	expect(requests('memberSceneContinuation')).toEqual([
		{ action: 'cancel', ...previous },
		{ action: 'consent', ...selected }
	]);
	expect(requests('readMemberScene')).toEqual([]);
	await button('View scene').click();
	await expect.element(screen.getByText('A quiet harbour')).toBeVisible();
	expect(requests('readMemberScene')).toEqual([{ id }]);
	const browserState = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of [activity.choice, activity.cursor, world, id])
		expect(browserState).not.toContain(value);
});

// Never treat a different request or a broader purpose as consent for this click.
it.each([{ id: crypto.randomUUID() }, { purpose: 'post' }])(
	'refuses substituted Activity approval %o',
	async (replacement) => {
		const requests = respond({
			memberActivity: [Response.json({ actor, world, pending: selected })],
			memberSceneContinuation: [
				Response.json({ pending: { ...selected, ...replacement, status: 'ready' } })
			]
		});

		prepareWorld(actor, world, activity)?.arrive();
		const screen = await render(MemberPage, props);
		await screen.getByRole('button', { name: 'Allow scene reading' }).click();
		await expect
			.element(screen.getByRole('button', { name: 'Check pending request' }))
			.toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'View scene' }))
			.not.toBeInTheDocument();
		expect(requests('readMemberScene')).toEqual([]);
	}
);

// The previous tab's failed approval must not lock a new account's active request.
it('ignores a late 401 from Activity consent after switching accounts', async () => {
	const late = Promise.withResolvers<Response>();

	const requests = respond({
		memberActivity: [Response.json({ actor, world, pending: selected })],
		memberSceneContinuation: [late.promise]
	});

	prepareWorld(actor, world, activity)?.arrive();
	const screen = await render(MemberPage, props);
	await screen.getByRole('button', { name: 'Allow scene reading' }).click();
	await expect.poll(() => requests('memberSceneContinuation')).toHaveLength(1);
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'ready' } as const;
	await screen.rerender({ data: { ...props.data, session: other, pending } });
	late.resolve(new Response(null, { status: 401 }));
	await new Promise(requestAnimationFrame);
	await expect.element(screen.getByRole('button', { name: 'View scene' })).toBeEnabled();
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
	expect(requests('readMemberScene')).toEqual([]);
});

// A failed approval can mean expiry or sign-out. Neither permits retaining the
// private overview. Only the signed-in player can check for another request.
it.each([401, 404])('withdraws the World on a terminal %i from scene consent', async (status) => {
	const requests = respond({
		memberSceneContinuation: [
			Response.json({ directory: 'sole', pending: selected }),
			new Response(null, { status })
		]
	});

	const screen = await render(MemberPage, props);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await button('Check member access').click();
	await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
	await button('View scene').click();
	await button('Allow scene reading').click();
	await expect.element(button(status === 401 ? 'Reload' : 'Check pending request')).toBeVisible();
	expect(document.body.textContent).not.toContain(overview.details.displayName);
	await expect.element(button('Allow scene reading')).not.toBeInTheDocument();
	expect(requests('readMemberScene')).toEqual([]);
});

const managedScene = {
	actor,
	world,
	id,
	cast: [actor, other.did],
	memberRoles: [],
	sceneCid: 'first',
	opener: actor,
	closed: false,
	archived: false
};

// A lookup can succeed after removal. The editor must withdraw the whole
// scene, not leave the reader and composer visible behind a closed roster.
it.each(['outside', 'invited', 'characters'])(
	'withdraws private play when the cast lookup loses World access (%s)',
	async (lookup) => {
		const body = 'Footprints near the ford';
		respond({
			memberOverview: [Response.json(sceneGm)],
			readMemberScene: [page(body, first)],
			memberProgress: [Response.json({ id })],
			memberSceneEdit: [Response.json(managedScene)],
			membership: [
				Response.json({ status: lookup, membersOnly: true, archived: lookup === 'outside' })
			],
			memberCharacters: [Response.json({ error: 'Forbidden' }, { status: 403 })]
		});
		const screen = await openWriter();
		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		await button('Manage scene').click();
		await expect.element(screen.getByText(body)).toBeVisible();
		await button(lookup === 'characters' ? 'Choose characters' : 'Choose from members').click();
		await expect.element(button('Check pending request')).toBeVisible();
		await expect
			.element(screen.getByRole('textbox', { name: 'Write a post' }))
			.not.toBeInTheDocument();

		for (const text of [title, body, other.did, overview.details.displayName])
			expect(screen.container.textContent).not.toContain(text);
	}
);

// Retrying a failed overview by World alone would orphan a suspended editor.
it('restores a co-GM’s interrupted cast edit only after fresh scene and management checks', async () => {
	const requests = respond({
		memberOverview: [
			Response.json(sceneGm),
			new Response(null, { status: 503 }),
			Response.json(sceneGm)
		],
		readMemberScene: [page('A fresh start', first), page('A new day', first)],
		memberProgress: [Response.json({ id }), Response.json({ id })],
		memberSceneEdit: [Response.json(managedScene), Response.json(managedScene)]
	});

	const screen = await reader();
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('View scene').click();
	await button('Manage scene').click();
	await button(`Remove ${other.did} from cast`).click();
	await expect.element(button('Review cast')).toBeEnabled();
	switchTabs();
	await expect.element(button('Review cast')).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('A fresh start');
	await button('View scene').click();
	await button('Check World access').click();
	await expect.element(button('Check scene access')).toBeEnabled();
	expect(requests('memberSceneEdit')).toHaveLength(1);
	await button('Check scene access').click();
	await expect.element(button('Review cast')).toBeEnabled();
	expect(requests('memberSceneEdit')).toEqual(Array(2).fill({ actor, id, action: 'status' }));
	expect(requests('memberOverview')).toEqual(Array(3).fill({ actor, id }));
});

// A transient roster failure must conceal a notebook, not drop the only copy
// of an edit or release it when the roster alone recovers.
it('keeps unsaved notes through a failed membership refresh until an explicit reread', async () => {
	vi.spyOn(app, 'data', 'get').mockReturnValue({ session: { did: actor } });
	const get = { actor, world, action: 'get' };
	const saved = { ...get, body: 'Earlier field notes', revision: crypto.randomUUID() };
	const edits = 'Another footprint in the mud';

	const requests = respond({
		membership: [
			Response.json({ status: 'member', membersOnly: true }),
			new Response(null, { status: 503 })
		],
		playerNotes: [Response.json(saved), Response.json(saved)]
	});

	const screen = await render(MemberPage, props);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Notebook text' });
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await button('Check invitations').click();
	await button('My notes').click();
	await editor.fill(edits);
	switchTabs();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/couldn’t check membership/);
	await expect.element(editor).not.toBeInTheDocument();
	await button('Refresh membership').click();
	await expect.element(button('Resume notes')).toBeEnabled();
	await expect.element(editor).not.toBeInTheDocument();
	expect(requests('playerNotes')).toEqual([get]);
	await button('Resume notes').click();
	await expect.element(editor).toHaveValue(edits);
	await expect.element(screen.getByText(saved.body)).toBeVisible();
	expect(requests('playerNotes')).toEqual([get, get]);
});

// A save can lose a race with archiving. The writer needs a checked way to
// copy their local edits, not a second write or a stale view of the World.
it.each(['Overview', 'Play'])(
	'preserves unsaved %s notes for read-only comparison after an archive',
	async (panel) => {
		const get = { actor, world, action: 'get' };
		const saved = { ...get, body: 'The pier was deserted', revision: crypto.randomUUID() };
		const edits = 'A boat appeared';
		const archived = { ...overview, archived: true };

		const requests = respond({
			membership: [
				Response.json({ status: 'member', membersOnly: true }),
				Response.json({ status: 'member', membersOnly: true, archived: true })
			],
			memberOverview: [Response.json(overview), Response.json(archived), Response.json(archived)],
			readMemberScene: [page('Before archive', first), page('After archive', first)],
			memberProgress: [Response.json({ id }), Response.json({ id })],
			playerNotes: [
				Response.json(saved),
				Response.json({ error: 'NotFound' }, { status: 404 }),
				Response.json(saved)
			]
		});

		if (panel === 'Play') vi.spyOn(app, 'data', 'get').mockReturnValue({ session: { did: actor } });
		const screen = panel === 'Play' ? await openWriter() : await visitOverview();
		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		await button('My notes').click();
		const editor = screen.getByRole('textbox', { name: 'Notebook text' });
		await editor.fill(edits);
		await button('Save notes').click();
		await expect.element(editor).not.toBeInTheDocument();
		expect(screen.container.textContent).not.toContain(overview.details.displayName);
		await button(panel === 'Play' ? 'View scene' : 'Check World access').click();
		await expect.element(button('Resume notes')).toBeEnabled();
		expect(requests('playerNotes')).toHaveLength(2);
		await button('Resume notes').click();
		const copy = screen.getByRole('group', { name: 'Personal notes' }).getByRole('textbox');
		await expect.element(copy).toHaveValue(edits);
		await expect.element(copy).toHaveAttribute('readonly');
		await expect.element(screen.getByText(saved.body)).toBeVisible();
		await button('Keep my edits').click();
		await expect.element(button('Save notes')).not.toBeInTheDocument();
		expect(requests('playerNotes')).toEqual([
			get,
			{ actor, world, action: 'save', membersOnly: true, revision: saved.revision, body: edits },
			get
		]);
	}
);

// Home and Inbox supply a choice, not a reading position or permission to fetch prose.
it('waits for consent and a fresh mark before reading only the unread Activity page', async () => {
	const status = Promise.withResolvers<Response>();

	const requests = respond({
		memberActivity: [Response.json({ actor, world, pending: selected })],
		memberSceneContinuation: [Response.json({ pending: { ...selected, status: 'ready' } })],
		memberProgress: [status.promise, Response.json({ id, bookmark })],
		readMemberScene: [page('A distant horn', resumed), page('The crossing', first, true)]
	});

	prepareWorld(actor, world, activity)?.arrive();
	const screen = await render(MemberPage, props);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const jump = button('Continue from saved place');
	await expect.element(button('Allow scene reading')).toBeEnabled();
	await expect.element(jump).not.toBeInTheDocument();
	await button('Allow scene reading').click();
	await expect.element(jump).toBeEnabled();
	expect(requests('memberProgress')).toEqual([]);
	await jump.click();
	const check = { actor, id, action: 'status' };
	await expect.poll(() => requests('memberProgress')).toEqual([check]);
	expect(requests('readMemberScene')).toEqual([]);
	await expect.element(button('View scene')).toBeDisabled();
	status.resolve(Response.json({ id, bookmark }));
	await expect.element(screen.getByText('A distant horn')).toBeVisible();
	await expect.element(screen.getByText('Unread', { exact: true })).toBeVisible();
	expect(requests('readMemberScene')).toEqual([{ id, after: bookmark }]);
	await button('First page').click();
	await expect.element(screen.getByText('The crossing')).toBeVisible();
	expect(requests('readMemberScene')).toEqual([{ id, after: bookmark }, { id }]);
	expect(requests('memberProgress')).toEqual([check, check]);
	const saved = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of [id, title, 'A distant horn', JSON.stringify(bookmark)])
		expect(saved).not.toContain(value);
});

// A mismatched reply cannot be used to jump or silently treated as a first visit.
it('starts on the first page only after confirming that the selected scene has no mark', async () => {
	const requests = respond({
		memberProgress: [Response.json({ id: crypto.randomUUID(), bookmark }), Response.json({ id })],
		readMemberScene: [page('Opening lines', first)]
	});

	const screen = await reader();
	const jump = screen.getByRole('button', { name: 'Continue from saved place' });
	await jump.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(requests('readMemberScene')).toEqual([]);
	await jump.click();
	await expect.element(screen.getByText('Opening lines')).toBeVisible();
	expect(requests('readMemberScene')).toEqual([{ id }]);
	expect(requests('memberProgress')).toEqual(Array(2).fill({ actor, id, action: 'status' }));
});

// Checking document.hidden only when the reply arrives would reopen a returned tab.
it.each(['account switch', 'hidden tab', 'failed account check'])(
	'ignores a late mark after interruption: %s',
	async (interruption) => {
		const status = Promise.withResolvers<Response>();
		const requests = respond({ memberProgress: [status.promise] });
		const screen = await reader();
		const jump = screen.getByRole('button', { name: 'Continue from saved place' });
		await jump.click();
		await expect.poll(() => requests('memberProgress')).toHaveLength(1);

		if (interruption === 'account switch') {
			const pending = { ...selected, id: crypto.randomUUID(), status: 'ready' } as const;
			await screen.rerender({ data: { ...props.data, session: other, pending } });
		} else if (interruption === 'hidden tab') switchTabs();
		else window.dispatchEvent(new Event('motet:account-check-failed'));

		status.resolve(Response.json({ id, bookmark }));
		await expect.element(jump).toBeEnabled();
		expect(requests('readMemberScene')).toEqual([]);
	}
);

// A late page must not revive the composer or replace an interrupted draft.
it('resumes unsent text only on a fresh page for the same posting choice', async () => {
	const late = Promise.withResolvers<Response>();

	const requests = respond({
		memberProgress: Array.from({ length: 3 }, () => Response.json({ id, bookmark })),
		readMemberScene: [page('A sheltered bay', first, true), late.promise, page('A fire', resumed)]
	});

	const screen = await openWriter();
	const jump = screen.getByRole('button', { name: 'Continue from saved place' });
	const text = screen.getByRole('textbox', { name: 'Write a post' });
	await text.fill('We make camp');
	await jump.click();
	await expect.poll(() => requests('readMemberScene')).toHaveLength(2);
	switchTabs();
	late.resolve(page('Stale page', resumed));
	await expect.element(jump).toBeEnabled();
	await expect.element(text).not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain('Stale page');
	await jump.click();
	await expect.element(screen.getByText('A fire', { exact: true })).toBeVisible();
	await expect.element(text).toHaveValue('We make camp');
	expect(requests('memberDraft')).toEqual([]);
	expect(requests('submitMembersPost')).toEqual([]);
});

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
		memberProgress: [
			Response.json({ id, bookmark: first }),
			...Array.from({ length: 4 }, () => Response.json({ id, bookmark }))
		]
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

// A refusal must block a pending jump and hide even a page that arrived before the refusal.
it.each(['Continue from saved place', 'Next page'])(
	'withdraws both pages and the World when a late status rejects %s',
	async (action) => {
		const late = Promise.withResolvers<Response>();

		const requests = respond({
			readMemberScene: [page('Before the storm', first, true), page('After the storm', resumed)],
			memberProgress: [Response.json({ id, bookmark }), late.promise]
		});

		const screen = await reader();
		await screen.getByRole('button', { name: 'View scene' }).click();
		await expect.element(screen.getByText('Before the storm')).toBeVisible();
		await expect.element(screen.getByText(overview.details.displayName)).toBeVisible();
		await screen.getByRole('button', { name: action }).click();
		await expect.poll(() => requests('memberProgress')).toHaveLength(2);
		expect(requests('readMemberScene')).toHaveLength(action === 'Next page' ? 2 : 1);
		await expect.element(screen.getByText('After the storm')).not.toBeInTheDocument();
		late.resolve(Response.json({ error: 'Forbidden' }, { status: 403 }));
		await expect.element(screen.getByRole('textbox', { name: 'World DID' })).toBeVisible();
		await expect.element(screen.getByRole('alert')).toBeVisible();

		for (const text of [
			title,
			'Before the storm',
			'After the storm',
			overview.details.displayName
		]) {
			expect(document.body.textContent).not.toContain(text);
		}

		await expect
			.element(screen.getByRole('button', { name: 'View scene' }))
			.not.toBeInTheDocument();
	}
);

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
it.each(['archived', 'closed'])(
	'requires consent and an explicit load to copy a saved draft when %s',
	async (state) => {
		const post = { id: crypto.randomUUID(), purpose: 'post', status: 'selected' };
		const readOnly = { title, [state]: true, places: [] };
		const body = 'A letter never sent';

		const requests = respond({
			readMemberScene: [Response.json(readOnly), Response.json(readOnly)],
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
	}
);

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
	switchTabs();
	await expect.element(copy).not.toBeInTheDocument();
	await expect.element(reveal).toBeVisible();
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

		switchTabs();
		expect(screen.container.querySelector('textarea')).toBeNull();
		await screen.getByRole('button', { name: 'Show draft text' }).click();
		await expect.element(copy).toHaveValue(text);
		window.dispatchEvent(new Event('motet:account-check-failed'));
		expect(screen.container.querySelector('textarea')).toBeNull();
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

	switchTabs();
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
