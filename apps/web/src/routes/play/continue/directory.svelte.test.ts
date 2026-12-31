import { afterEach, expect, it, vi } from 'vitest';
import { opening } from '#lib/member-play/attempt.js';
import { storePostAttempt } from '#lib/member-play/post.js';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../../test/member-requests.js';
import MemberSceneOpen from '#lib/member-play/MemberSceneOpen.svelte';
import MemberPage from './+page.svelte';
import type { PageProps } from './$types';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const label = 'Follow the river';
const choice = 'f'.repeat(64);
const title = 'A private title';

const props: PageProps = {
	params: {},
	form: null,
	data: {
		canManageInvites: false,
		playerDomain: null,
		memberPlayEnabled: true,
		session: { did: actor, handle: 'member.example.test' },
		memberPlay: 'available',
		pending: null,
		postingAvailable: false
	}
};

afterEach(() => {
	vi.unstubAllGlobals();
	opening.write(actor, null);
	storePostAttempt(actor, null);
});

// Renew only the displayed account. Reusing the add-account flow would reject this same DID as a duplicate.
it('lets a player renew directory access without replacing other accounts or forwarding query parameters', async () => {
	const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const screen = await render(MemberPage, props);
	await screen.getByRole('button', { name: 'Show my Worlds and invitations' }).click();
	const update = screen.getByRole('button', { name: 'Update permissions' });
	await expect.element(update).toBeVisible();
	expect(requests).toEqual([{}]);

	const starts: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		starts.push({
			path: input,
			actor: request.headers.get('X-Motet-Account'),
			...Object.fromEntries(await request.formData())
		});

		return new Response(null, { status: 409 });
	});
	await update.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(starts).toEqual([
		{ path: '/oauth/sign-in', actor, identifier: actor, renew: 'true', returnTo: location.pathname }
	]);
});

// A public editor would persist the draft or lose the original field when the World changes.
it('keeps new private sheets in memory, retries unchanged and edits the frozen template', async () => {
	const fields = [{ id: 'rank', label: 'Rank', kind: 'short', required: true }];
	const sheet = { fields, answers: [{ id: 'rank', value: ['Warden'] }] };

	const card = {
		id: '3lkpm73o53k42',
		revision: '3lkpm73o53k43',
		author: actor,
		name: 'Birch',
		sheet
	};

	const requests = replies(
		Response.json({ status: 'member', membersOnly: true }),
		Response.json({ world, actor, entries: [], sheetFields: fields }),
		new Response(null, { status: 504 }),
		Response.json({ world, actor, entries: [card], sheetFields: [] }),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ world, actor, entries: [], sheetFields: [] })
	);

	const screen = await render(MemberPage, props);
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check invitations' }).click();
	await screen.getByRole('button', { name: 'Characters' }).click();
	await screen.getByRole('button', { name: 'New character' }).click();
	await screen.getByRole('textbox', { name: 'Name', exact: true }).fill(card.name);
	const rank = screen.getByRole('textbox', { name: 'Rank' });
	await rank.fill('Warden');
	await screen.getByRole('button', { name: 'Save character' }).click();
	await expect.element(rank).toBeDisabled();
	await screen.getByRole('button', { name: 'Retry same change' }).click();
	await screen.getByRole('button', { name: 'Edit character' }).click();
	await expect.element(rank).toHaveValue('Warden');
	expect(requests[2]).toEqual({
		actor,
		world,
		action: 'create',
		op: expect.any(String),
		name: card.name,
		sheet
	});
	expect(requests[3]).toEqual(requests[2]);
	const saved = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

	for (const value of [card.id, card.name, 'Warden']) expect(saved).not.toContain(value);
	// Another tab can switch the account behind the editor. Rechecking must neither
	// revive a private form without membership nor replace the writer's only draft.
	await rank.fill('A new rank');
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(rank).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain(card.name);
	const check = screen.getByRole('button', { name: 'Check character access' });
	await check.click();
	await expect.element(screen.getByText('Character access could not be confirmed.')).toBeVisible();
	await expect.element(rank).not.toBeInTheDocument();
	await check.click();
	await expect.element(rank).toHaveValue('A new rank');
	expect(requests.slice(4)).toEqual([
		{ world, actor, action: 'list' },
		{ world, actor, action: 'list' }
	]);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain('A new rank');
});

// A removed player must not keep invisible roles. Reselecting just one character must not revive the others.
it('adds the player once and stages only the chosen private revision, never its name', async () => {
	const entry = {
		id: '3lkpm73o53k42',
		revision: '3lkpm73o53k43',
		author: 'did:web:example.test',
		name: 'Birch'
	};

	const other = { ...entry, id: '3lkpm73o53k44', name: 'Ash' };

	const requests = replies(
		Response.json({ world, actor, owner: true, entries: [entry, other] }),
		Response.json({ world, actor, owner: true, entries: [entry, other] }),
		Response.json({ attempt: crypto.randomUUID() })
	);

	const screen = await render(MemberSceneOpen, { world, actor, onrecheck: async () => {} });
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await screen.getByRole('button', { name: 'Choose characters' }).click();
	const choose = screen.getByRole('button', { name: /^Birch/ });
	await choose.click();
	await screen.getByRole('button', { name: /^Ash/ }).click();
	await screen.getByRole('button', { name: 'Remove did:web:example.test from cast' }).click();
	await choose.click();
	await screen.getByRole('button', { name: 'Review scene' }).click();
	await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
	expect(document.body.textContent).not.toContain('Ash');
	expect(requests[2]).toEqual({
		action: 'stage',
		world,
		title,
		cast: [entry.author],
		memberCharacters: [{ id: entry.id, revision: entry.revision }]
	});
});

// A default label copied from the title would expose it to every member before scene approval.
it.each(['', label])(
	'stages only an explicit directory label (%s), separate from the title',
	async (directoryLabel) => {
		const requests = replies(Response.json({ attempt: crypto.randomUUID() }));

		const screen = await render(MemberSceneOpen, {
			world,
			actor,
			onrecheck: async () => {}
		});

		await screen.getByRole('button', { name: 'Open a scene' }).click();
		await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);

		if (directoryLabel)
			await screen
				.getByRole('textbox', { name: 'Directory label (optional)' })
				.fill(directoryLabel);

		await screen.getByRole('button', { name: 'Review scene' }).click();
		await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
		const stage = { action: 'stage', world, title, cast: [] };

		expect(requests).toEqual([directoryLabel ? { ...stage, directoryLabel } : stage]);
	}
);

// Even one visible label among several scenes needs an explicit choice, not implicit consent or a read.
it('sends only the chosen opaque value and forgets the label when access is stale', async () => {
	const requests = replies(
		Response.json({ directory: 'multiple', choices: [{ label, choice, title }] }),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const screen = await render(MemberPage, props);
	const shared = screen.getByRole('region', { name: 'Shared scenes' });

	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check member access' }).click();
	await expect.element(shared).toBeVisible();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	await expect.element(screen.getByText(choice)).not.toBeInTheDocument();
	expect(requests).toEqual([{ action: 'selectRoster', world }]);
	await shared.getByRole('button', { name: label }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(shared).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'View scene' })).not.toBeInTheDocument();
	expect(requests).toEqual([
		{ action: 'selectRoster', world },
		{ action: 'selectLabel', world, choice }
	]);

	const saved = JSON.stringify([
		localStorage,
		sessionStorage,
		history.state,
		decodeURIComponent(location.href)
	]);

	for (const value of [world, label, choice]) {
		expect(saved).not.toContain(value);
	}
});

// A role says nothing about who can read scenes. A public World must not send
// the player to private consent, including accounts without private play.
it.each([
	{ status: 'owner', memberPlay: 'available' },
	{ status: 'member', memberPlay: 'off' }
] as const)(
	'opens a public World by DID for a $status without private consent',
	async ({ status, memberPlay }) => {
		const requests = replies(
			Response.json({ status, membersOnly: false, invitations: [], members: [] })
		);

		const screen = await render(MemberPage, { ...props, data: { ...props.data, memberPlay } });
		await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
		await screen.getByRole('button', { name: 'Check invitations' }).click();
		await expect
			.element(screen.getByRole('link', { name: 'View public World' }))
			.toHaveAttribute('href', `/w/${encodeURIComponent(world)}`);
		await expect
			.element(screen.getByRole('button', { name: 'Find scenes' }))
			.not.toBeInTheDocument();
		expect(requests).toEqual([
			{ action: 'status', world, actor, membersOnly: memberPlay === 'available' }
		]);
	}
);

// A stale public row must never put the DID in a link after a private status
// reply. Losing the next reply must remove the previous owner's controls.
it('uses the live scene policy and withdraws access when membership cannot be checked', async () => {
	replies(
		Response.json({
			worlds: [{ did: world, displayName: title, status: 'owner', membersOnly: false }]
		}),
		Response.json({ status: 'owner', membersOnly: true, invitations: [], members: [] })
	);
	const screen = await render(MemberPage, props);
	await screen.getByRole('button', { name: 'Show my Worlds and invitations' }).click();
	await screen.getByRole('button', { name: /A private title/ }).click();
	const check = screen.getByRole('button', { name: 'Check access to open scenes' });
	const publicWorld = screen.getByRole('link', { name: 'View public World' });
	await expect.element(check).toBeVisible();
	await expect.element(publicWorld).not.toBeInTheDocument();
	const refresh = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => refresh.promise);
	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(check).toBeDisabled();
	refresh.resolve(new Response(null, { status: 503 }));
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(check).not.toBeInTheDocument();
	await expect.element(publicWorld).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Invite player' }))
		.not.toBeInTheDocument();
});

// A direct invitation has no directory row. Neither the invitation nor a
// policy-free role can safely identify a private World for a roster request.
it('waits for a confirmed private membership and a click before looking for scenes by DID', async () => {
	const requests = replies(
		Response.json({ status: 'invited', revision: 'r', membersOnly: true }),
		Response.json({ status: 'member' }),
		Response.json({ status: 'member', membersOnly: true }),
		Response.json({ directory: 'empty' })
	);

	const screen = await render(MemberPage, props);
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check invitations' }).click();
	const play = screen.getByRole('button', { name: 'Find scenes' });
	await screen.getByRole('button', { name: 'Accept invitation' }).click();
	await expect.element(screen.getByText('You’re a member of this World.')).toBeVisible();
	await expect.element(play).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(play).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'View public World' }))
		.not.toBeInTheDocument();
	expect(requests).toHaveLength(3);
	await play.click();
	await expect.element(screen.getByText('No scenes yet.')).toBeVisible();
	expect(requests.at(-1)).toEqual({ action: 'selectRoster', world });
});

// An inferred permission from a directory row would reveal scenes before acceptance,
// and an actor link for a private World would leave its ID in history and server logs.
it('accepting a listed invitation still requires an explicit scene lookup', async () => {
	const item = {
		did: world,
		handle: 'handle.invalid',
		displayName: title,
		membersOnly: true,
		status: 'invited'
	};

	const requests = replies(
		Response.json({ worlds: [], cursor: 'next' }),
		Response.json({ worlds: [item] }),
		Response.json({ status: 'invited', revision: 'r' }),
		Response.json({ status: 'member' }),
		Response.json({ directory: 'empty' })
	);

	const screen = await render(MemberPage, props);
	expect(requests).toEqual([]);
	await screen.getByRole('button', { name: 'Show my Worlds and invitations' }).click();
	await screen.getByRole('button', { name: 'More Worlds' }).click();
	const invite = screen.getByRole('button', { name: /A private title/ });
	await expect.element(invite).toHaveTextContent(world);
	expect(document.body.textContent).not.toContain('handle.invalid');
	await invite.click();
	await expect.element(screen.getByRole('heading', { name: title })).toBeVisible();
	expect(document.body.textContent).not.toContain('handle.invalid');
	const play = screen.getByRole('button', { name: 'Find scenes' });
	await expect.element(play).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Accept invitation' }).click();
	await expect.element(play).toBeVisible();
	expect(requests).toHaveLength(4);
	expect(requests[1]).toEqual({ cursor: 'next' });
	expect(requests[3]).toMatchObject({ action: 'accept', world, revision: 'r' });

	for (const link of screen.getByRole('link').elements()) {
		expect(decodeURIComponent(link.getAttribute('href') ?? '')).not.toContain(world);
	}

	await play.click();
	await expect.element(screen.getByText('Member access confirmed.')).toBeVisible();
	expect(requests.at(-1)).toEqual({ action: 'selectRoster', world });
	const saved = JSON.stringify([localStorage, sessionStorage, history.state]);
	expect(saved).not.toContain(title);
	expect(saved).not.toContain(world);
});

async function ownerRoster(...responses: Response[]) {
	const requests = replies(
		Response.json({ status: 'owner', membersOnly: true, members: [], invitations: [] }),
		...responses
	);

	const screen = await render(MemberPage, props);
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check invitations' }).click();

	return { screen, requests };
}

// Hosts without the member overview still support owner settings. Requiring
// both endpoints on return would leave the only copy of the edit unreachable.
it('checks the owner directly to resume a private edit without a member overview', async () => {
	const settings = {
		world,
		revision: 'first',
		public: false,
		membersOnly: true,
		details: { displayName: 'Harbour', joinPolicy: 'invite' }
	};

	const { screen, requests } = await ownerRoster(Response.json(settings), Response.json(settings));
	await screen.getByRole('button', { name: 'Manage World' }).click();
	await screen.getByRole('button', { name: 'About and rules' }).click();
	const about = screen.getByRole('textbox', { name: 'About' });
	const draft = 'A table beneath the bridge';
	await about.fill(draft);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(about).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain(draft);
	await screen.getByRole('button', { name: 'Check World access' }).click();
	await expect.element(about).toHaveValue(draft);
	const check = { actor, world, action: 'get', membersOnly: true };
	expect(requests.slice(1)).toEqual([check, check]);
});

async function sceneSetup(...responses: Response[]) {
	const { screen, requests } = await ownerRoster(
		Response.json({ did: world, access: 'member', sceneRead: 'membersOnly' }),
		...responses
	);

	await screen.getByRole('button', { name: 'Check access to open scenes' }).click();
	await screen.getByRole('button', { name: 'Open a scene' }).click();

	return { screen, requests };
}

const birch = {
	id: '3lkpm73o53k45',
	revision: '3lkpm73o53k46',
	author: 'did:web:example.test',
	name: 'Birch'
};

function names(entries = [birch], cursor?: string) {
	return Response.json({ actor, world, owner: true, entries, cursor });
}

function switchTabs() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
}

// Returning to the editor confirms membership, not that the old sheet still exists.
it('keeps unsaved edits until confirmed cancellation without reopening a deleted sheet', async () => {
	const own = { ...birch, author: actor };
	const { screen } = await ownerRoster(names([own]), names([own]), names([]), names([]));
	await screen.getByRole('button', { name: 'Characters' }).click();
	await screen.getByRole('button', { name: /^Birch/ }).click();
	await screen.getByRole('button', { name: 'Edit character' }).click();
	const name = screen.getByRole('textbox', { name: 'Name', exact: true });
	await name.fill('Ash');
	switchTabs();
	await screen.getByRole('button', { name: 'Check character access' }).click();
	const cancel = screen.getByRole('button', { name: 'Cancel', exact: true });
	vi.stubGlobal('confirm', () => false);
	await cancel.click();
	await expect.element(name).toHaveValue('Ash');
	vi.stubGlobal('confirm', () => true);
	await cancel.click();
	await expect.element(screen.getByText('No characters here yet.')).toBeVisible();
	expect(document.body.textContent).not.toContain(own.name);
});

// A page with no visible authors is not the end of the list. An earlier cursor
// must not bring a departed author's sheet back into the picker.
it('checks the selected page before staging and refuses a backward cursor', async () => {
	const cursor = '3lkpm73o53k44';

	const { screen, requests } = await sceneSetup(
		names([], cursor),
		names(),
		names([]),
		names([], cursor),
		names([birch], '3lkpm73o53k43')
	);

	const choose = screen.getByRole('button', { name: 'Choose characters' });
	const more = screen.getByRole('button', { name: 'More characters' });
	const select = screen.getByRole('button', { name: /^Birch/ });
	const input = screen.getByRole('textbox', { name: 'Scene title' });
	await input.fill(title);
	await choose.click();
	await more.click();
	await select.click();
	await screen.getByRole('button', { name: 'Review scene' }).click();
	await expect.element(screen.getByText(/A character changed/)).toBeVisible();
	await expect.element(input).toHaveValue(title);
	expect(requests.at(-1)).toEqual({ world, actor, action: 'list', cursor });
	await choose.click();
	await more.click();
	await expect.element(screen.getByText(/Couldn’t load characters/)).toBeVisible();
	await expect.element(select).not.toBeInTheDocument();
	expect(requests.slice(2)).toHaveLength(5);
});

async function assignedScene(...responses: Response[]) {
	const { screen, requests } = await sceneSetup(names(), ...responses);
	const input = screen.getByRole('textbox', { name: 'Scene title' });
	const directory = screen.getByRole('textbox', { name: 'Directory label (optional)' });
	await input.fill(title);
	await directory.fill(label);
	await screen.getByRole('button', { name: 'Choose characters' }).click();
	await screen.getByRole('button', { name: /^Birch/ }).click();

	return { screen, requests, input, directory };
}

// A character adds its author to the separate cast picker. Hiding only the directory
// would expose that DID even after the owner removed the character.
it.each([false, true])(
	'conceals a refused directory without losing unfinished cast input (role removed: %s)',
	async (removed) => {
		const { screen, input, requests } = await assignedScene(
			Response.json({ error: 'Forbidden' }, { status: 403 }),
			Response.json({ error: 'Forbidden' }, { status: 403 }),
			names()
		);

		const draft = screen.getByRole('region', { name: 'Open a scene' });
		const player = draft.getByRole('combobox', { name: 'Cast members (optional)' });
		const pending = 'did:plc:cccccccccccccccccccccccc';
		await player.fill(pending);

		if (removed) await draft.getByRole('button', { name: 'Remove Birch' }).click();
		await draft.getByRole('button', { name: 'Refresh characters' }).click();
		await expect.element(draft.getByRole('alert')).toBeVisible();
		await expect.element(draft).not.toHaveTextContent(birch.name);
		await expect.element(draft).not.toHaveTextContent(birch.author);
		await expect.element(draft.getByRole('button', { name: 'Review scene' })).toBeDisabled();

		const check = draft.getByRole('button', {
			name: removed ? 'Check cast access' : 'Check selected characters'
		});

		await check.click();
		await expect.element(check).toBeVisible();
		await expect.element(draft).not.toHaveTextContent(birch.author);
		await check.click();
		await expect.element(draft).toHaveTextContent(birch.author);
		await expect.element(player).toHaveValue(pending);
		await expect.element(input).toHaveValue(title);

		if (!removed) await expect.element(draft).toHaveTextContent(birch.name);
		expect(requests.at(-1)).toEqual({ world, actor, action: 'list' });
	}
);

// A prepared scene is not evidence that the opener still has access. Discarding
// its attempt on denial would also make a later retry a second opening.
it.each([
	{ error: 'Forbidden', status: 403 },
	{ error: 'AuthRequired', status: 401 }
])(
	'hides the reviewed assignment on $error but retains the exact opening',
	async ({ error, status }) => {
		const attempt = crypto.randomUUID();

		const { screen, requests } = await assignedScene(
			names(),
			Response.json({ attempt }),
			Response.json({ error }, { status }),
			new Response(null, { status: 504 })
		);

		await screen.getByRole('button', { name: 'Review scene' }).click();
		const review = screen.getByRole('region', { name: 'Review your scene' });
		await expect.element(review).toHaveTextContent(birch.name);
		await expect.element(review).toHaveTextContent(birch.author);
		await review.getByRole('button', { name: 'Open scene', exact: true }).click();

		if (status === 401) {
			// No retry in an unverified tab. Only the original player's opaque
			// hint and a matching live continuation can unlock it on return.
			await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
			await expect.element(review).not.toBeInTheDocument();
			expect(screen.container.innerHTML).not.toContain(world);
			expect(screen.container.innerHTML).not.toContain(birch.author);
			expect(opening.read(actor)).toBe(attempt);
			expect(requests.slice(5)).toEqual([{ attempt }]);

			return;
		}

		await expect.element(review.getByRole('alert')).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Refresh membership' }))
			.not.toBeInTheDocument();
		await expect.element(review).not.toHaveTextContent(birch.name);
		await expect.element(review).not.toHaveTextContent(birch.author);
		await expect
			.element(review.getByRole('button', { name: /Edit scene|edit cast/ }))
			.not.toBeInTheDocument();
		expect(opening.read(actor)).toBe(attempt);
		await review.getByRole('button', { name: 'Retry the same opening' }).click();
		await expect.element(review.getByText(/couldn’t confirm the scene/)).toBeVisible();
		expect(requests.slice(5)).toEqual([{ attempt }, { attempt }]);
		const saved = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

		for (const value of [birch.name, birch.author, birch.id, birch.revision])
			expect(saved).not.toContain(value);
	}
);

const refusals = [
	{ error: 'Conflict', status: 409, message: /A character or its player/ },
	{ error: 'NotSupported', status: 501, message: /doesn’t support scenes with characters/ }
];

// A conflict or unsupported host can surface after staging. Abandoning the
// attempt is a separate choice, never an automatic cancellation or new opening.
it.each(refusals)(
	'keeps the staged title and label through explicit abandonment after a first $error',
	async ({ error, status }) => {
		const attempt = crypto.randomUUID();

		const { screen, requests, input, directory } = await assignedScene(
			names(),
			Response.json({ attempt }),
			Response.json({ error }, { status }),
			names(),
			Response.json({ attempt: crypto.randomUUID() })
		);

		await screen.getByRole('button', { name: 'Review scene' }).click();
		await screen.getByRole('button', { name: 'Open scene', exact: true }).click();
		const abandon = screen.getByRole('button', { name: 'Stop checking and edit cast' });
		vi.stubGlobal('confirm', () => false);
		await abandon.click();
		await expect
			.element(screen.getByRole('button', { name: 'Retry the same opening' }))
			.toBeVisible();
		expect(opening.read(actor)).toBe(attempt);
		vi.stubGlobal('confirm', () => true);
		await abandon.click();
		await expect.element(input).toHaveValue(title);
		await expect.element(directory).toHaveValue(label);
		expect(opening.read(actor)).toBeNull();
		expect(requests.slice(5)).toEqual([{ attempt }]);
		await screen.getByRole('button', { name: 'Check selected characters' }).click();
		await screen.getByRole('button', { name: 'Remove Birch' }).click();
		await screen.getByRole('button', { name: 'Review scene' }).click();
		await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
		expect(requests.at(-1)).toEqual({
			action: 'stage',
			world,
			title,
			cast: [birch.author],
			directoryLabel: label
		});
	}
);

// The first send could have opened the scene. Neither an unsupported host nor
// a conflict on replay can prove the first attempt failed.
it.each(refusals)(
	'retries only the exact reviewed cast after a lost response and later $error',
	async ({ error, status, message }) => {
		const attempt = crypto.randomUUID();

		const { screen, requests } = await assignedScene(
			names(),
			Response.json({ attempt }),
			new Response(null, { status: 504 }),
			Response.json({ error }, { status })
		);

		await screen.getByRole('button', { name: 'Review scene' }).click();
		await screen.getByRole('button', { name: 'Open scene', exact: true }).click();
		await screen.getByRole('button', { name: 'Retry the same opening' }).click();
		await expect.element(screen.getByText(message)).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: /Edit scene|edit cast/ }))
			.not.toBeInTheDocument();
		expect(opening.read(actor)).toBe(attempt);
		expect(requests.slice(5)).toEqual([{ attempt }, { attempt }]);
	}
);

// An owner remains a reader after archiving. A cached role must not preserve
// the option to start another scene or hide older ones.
it('withdraws scene setup but keeps scene lookup after an archive', async () => {
	const { screen, requests } = await ownerRoster(
		Response.json({
			status: 'owner',
			membersOnly: true,
			archived: true,
			members: [],
			invitations: []
		}),
		Response.json({ directory: 'empty' })
	);

	const check = screen.getByRole('button', { name: 'Check access to open scenes' });
	await expect.element(check).toBeVisible();
	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(check).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Find scenes' }).click();
	await expect.element(screen.getByText('No scenes yet.')).toBeVisible();
	expect(requests.at(-1)).toEqual({ action: 'selectRoster', world });
});

// Even a queued form submission could clear the editor if an invitation fails during setup.
it('keeps the roster read-only until the owner agrees to close scene setup', async () => {
	const { screen } = await ownerRoster();
	const invite = screen.getByRole('button', { name: 'Invite player' });
	const refresh = screen.getByRole('button', { name: 'Refresh membership' });
	const player = screen.getByRole('combobox', { name: 'Player handle or DID' });
	await player.fill('did:plc:cccccccccccccccccccccccc');
	await expect.element(invite).toBeEnabled();
	const access = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => access.promise);
	await screen.getByRole('button', { name: 'Check access to open scenes' }).click();
	await expect.element(refresh).toBeDisabled();
	await expect.element(invite).toBeDisabled();
	access.resolve(Response.json({ did: world, access: 'member', sceneRead: 'membersOnly' }));
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	const draft = screen.getByRole('textbox', { name: 'Scene title' });
	await draft.fill(title);
	await expect.element(player).toBeDisabled();
	await expect.element(refresh).toBeDisabled();
	await expect.element(invite).toBeDisabled();
	const requests = replies(new Response(null, { status: 503 }));
	invite.element().closest('form')?.requestSubmit();
	const close = screen.getByRole('button', { name: 'Close scene setup' });
	vi.stubGlobal('confirm', () => false);
	await close.click();
	await expect.element(draft).toHaveValue(title);
	expect(requests).toEqual([]);
	vi.stubGlobal('confirm', () => true);
	await close.click();
	await expect.element(invite).toBeEnabled();
	await refresh.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(invite).not.toBeInTheDocument();
	expect(requests).toEqual([{ action: 'status', world, actor, membersOnly: true }]);
});

// A veto after resetting the World would already have lost the picker or the staged attempt.
it('keeps private scene setup until the owner agrees to leave', async () => {
	const player = 'did:plc:cccccccccccccccccccccccc';

	const { screen, requests } = await sceneSetup(
		Response.json({ attempt: crypto.randomUUID() }),
		Response.json({ directory: 'empty' })
	);

	const manage = screen.getByRole('button', { name: 'Manage World' });
	const find = screen.getByRole('button', { name: 'Find scenes' });
	const cast = screen.getByRole('combobox', { name: 'Cast members (optional)' });

	const change = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	vi.stubGlobal('confirm', () => false);
	expect(change()).toBe(true);
	await cast.fill(player);
	await manage.click();
	await expect.element(cast).toHaveValue(player);
	await screen.getByRole('textbox', { name: 'Directory label (optional)' }).fill(label);
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await find.click();
	await screen.getByRole('button', { name: 'Back to member access' }).click();
	expect(change()).toBe(false);
	await screen.getByRole('button', { name: 'Review scene' }).click();
	await manage.click();
	await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
	expect(requests.slice(2)).toEqual([
		{ action: 'stage', world, title, cast: [player], directoryLabel: label }
	]);
	vi.stubGlobal('confirm', () => true);
	await find.click();
	await expect.element(screen.getByText('No scenes yet.')).toBeVisible();
	expect(requests.at(-1)).toEqual({ action: 'selectRoster', world });
	const saved = JSON.stringify([localStorage, sessionStorage, history.state]);

	for (const value of [title, label, player]) expect(saved).not.toContain(value);
});

// The page can be idle while its editor is awaiting the only copy of an attempt ID.
it('holds World navigation during staging and opening, then lets the owner continue', async () => {
	const { screen } = await sceneSetup();
	const stage = Promise.withResolvers<Response>();
	const open = Promise.withResolvers<Response>();

	const refresh = screen.getByRole('button', { name: 'Refresh membership' });

	const navigation = [
		'Find scenes',
		'Manage World',
		'Back to member access',
		'Close scene setup'
	].map((name) => screen.getByRole('button', { name }));

	const unload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	vi.stubGlobal('fetch', () => stage.promise);
	await screen.getByRole('button', { name: 'Review scene' }).click();

	for (const button of navigation) await expect.element(button).toBeDisabled();
	await expect.element(refresh).toBeDisabled();
	stage.resolve(Response.json({ attempt: crypto.randomUUID() }));
	await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
	await expect.element(refresh).toBeDisabled();
	expect(unload()).toBe(false);
	vi.stubGlobal('fetch', () => open.promise);
	await screen.getByRole('button', { name: 'Open scene', exact: true }).click();

	for (const button of navigation) await expect.element(button).toBeDisabled();
	await expect.element(refresh).toBeDisabled();
	open.resolve(
		Response.json({
			opened: true,
			continuation: 'selected',
			pending: { id: crypto.randomUUID(), purpose: 'read', status: 'selected' }
		})
	);
	await expect.element(screen.getByRole('link', { name: 'Continue to scene' })).toBeVisible();

	for (const button of navigation) await expect.element(button).toBeEnabled();
	expect(unload()).toBe(true);
});

// A forced account change cannot wait for the owner to discard a draft or for staging to finish.
it.each(['motet:changing-account', 'motet:stale-account', 'motet:leaving-account'])(
	'clears the private scene editor immediately on %s despite a pending review',
	async (event) => {
		const { screen } = await sceneSetup();
		const stage = Promise.withResolvers<Response>();
		vi.stubGlobal('fetch', () => stage.promise);
		vi.stubGlobal('confirm', () => false);
		await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
		await screen.getByRole('button', { name: 'Review scene' }).click();
		window.dispatchEvent(new Event(event));
		expect(screen.getByRole('textbox').elements()).toHaveLength(0);
		stage.resolve(Response.json({ attempt: crypto.randomUUID() }));
		await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
		await expect.element(screen.getByText(title)).not.toBeInTheDocument();
		expect(window.dispatchEvent(new Event('beforeunload', { cancelable: true }))).toBe(true);
	}
);

// A fresh open after a dropped response would duplicate the scene. The tab may
// keep the operation ID, not the title, label, player, or an instruction to send.
it('reload retries a private scene only by explicit confirmation of the original attempt', async () => {
	const attempt = crypto.randomUUID();
	const id = crypto.randomUUID();
	const player = 'did:plc:cccccccccccccccccccccccc';

	const requests = replies(
		Response.json({ attempt }),
		new Response(null, { status: 503 }),
		Response.json({
			opened: true,
			continuation: 'selected',
			pending: { id, purpose: 'read', status: 'selected' }
		})
	);

	const draft = await render(MemberSceneOpen, {
		world,
		actor,
		onrecheck: async () => {}
	});

	await draft.getByRole('button', { name: 'Open a scene' }).click();
	await draft.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await draft.getByRole('combobox', { name: 'Cast members (optional)' }).fill(player);
	await draft.getByRole('button', { name: 'Review scene' }).click();
	await draft.getByRole('button', { name: 'Open scene', exact: true }).click();
	await expect.element(draft.getByRole('alert')).toBeVisible();
	await draft.unmount();

	const other = await render(MemberPage, {
		...props,
		data: {
			...props.data,
			session: { did: 'did:plc:dddddddddddddddddddddddd', handle: 'other.example.test' },
			pending: { id: crypto.randomUUID(), purpose: 'read', status: 'opening' }
		}
	});

	await expect
		.element(other.getByText('Check the request in the tab where you started it.'))
		.toBeVisible();
	await expect
		.element(other.getByRole('button', { name: 'Retry the same opening' }))
		.not.toBeInTheDocument();
	await other.unmount();

	const screen = await render(MemberPage, {
		...props,
		data: { ...props.data, pending: { id, purpose: 'read', status: 'opening' } }
	});

	const retry = screen.getByRole('button', { name: 'Retry the same opening' });
	await expect.element(retry).toBeVisible();
	expect(requests).toEqual([{ action: 'stage', world, title, cast: [player] }, { attempt }]);

	for (const secret of [title, world, player])
		expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(secret);
	await retry.click();
	await expect.element(screen.getByRole('button', { name: 'View scene' })).toBeVisible();
	expect(requests.slice(1)).toEqual([{ attempt }, { attempt, continuationId: id }]);
	expect(opening.read(actor)).toBeNull();
});

// A hint can belong to an older opening. If the displayed claim has also expired,
// falling back to an unbound open could create that older scene.
it('retires a stale opening hint without dispatching a fresh opening', async () => {
	const attempt = crypto.randomUUID();
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'opening' } as const;
	opening.write(actor, attempt);
	const requests = replies(Response.json({ error: 'NotFound' }, { status: 404 }));
	const screen = await render(MemberPage, { ...props, data: { ...props.data, pending } });
	const retry = screen.getByRole('button', { name: 'Retry the same opening' });
	await expect.element(retry).toBeVisible();
	expect(requests).toHaveLength(0);
	await retry.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Check your scenes/);
	await expect.element(retry).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Cancel request' }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Show my Worlds and invitations' }))
		.toBeVisible();
	expect(requests).toEqual([{ attempt, continuationId: pending.id }]);
	expect(opening.read(actor)).toBeNull();
});

// A confirmed cancellation ends the displayed attempt, not a later draft in this tab.
it.each([false, true])(
	'clears only the cancelled opening hint (replaced: %s)',
	async (replaced) => {
		const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'opening' } as const;
		opening.write(actor, crypto.randomUUID());
		const requests = replies(Response.json({ pending: null }));
		const screen = await render(MemberPage, { ...props, data: { ...props.data, pending } });
		await expect
			.element(screen.getByRole('button', { name: 'Retry the same opening' }))
			.toBeVisible();
		const replacement = replaced ? crypto.randomUUID() : null;

		if (replacement) opening.write(actor, replacement);
		await screen.getByRole('button', { name: 'Cancel request' }).click();
		await expect.element(screen.getByRole('textbox', { name: 'World DID' })).toBeVisible();
		expect(requests).toEqual([{ action: 'cancel', ...pending }]);
		expect(opening.read(actor)).toBe(replacement);
	}
);

// The server reserves a choice before the World can refuse the opening. Losing
// tab storage must not strand the player or turn recovery into a second open.
it('releases only the displayed request after a refusal and a lost tab hint', async () => {
	const attempt = crypto.randomUUID();
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'opening' } as const;

	const { screen: draft, requests } = await sceneSetup(
		Response.json({ attempt }),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ pending: null }),
		Response.json({ directory: 'empty' })
	);

	await draft.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await draft.getByRole('button', { name: 'Review scene' }).click();
	await draft.getByRole('button', { name: 'Open scene', exact: true }).click();
	await expect.element(draft.getByRole('alert')).toBeVisible();
	await expect.element(draft.getByText(title)).not.toBeInTheDocument();
	await draft.unmount();
	opening.write(actor, null);

	const screen = await render(MemberPage, { ...props, data: { ...props.data, pending } });
	await expect
		.element(screen.getByRole('button', { name: 'Retry the same opening' }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Cancel request' }).click();
	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check member access' }).click();
	await expect.element(screen.getByText('No scenes yet.')).toBeVisible();
	expect(requests.slice(3)).toEqual([
		{ attempt },
		{ action: 'cancel', ...pending },
		{ action: 'selectRoster', world }
	]);
});

// A late receipt can confirm the scene but miss the selection. A stale cancellation
// must not discard the only retry ID or cancel a newer selection in its place.
it('keeps the original opening recoverable when cancellation finds a changed request', async () => {
	const attempt = crypto.randomUUID();
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'opening' } as const;
	opening.write(actor, attempt);

	const requests = replies(
		Response.json({ opened: true, continuation: 'unavailable' }),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const screen = await render(MemberPage, { ...props, data: { ...props.data, pending } });
	await screen.getByRole('button', { name: 'Retry the same opening' }).click();
	await expect.element(screen.getByText(/Scene opened/)).toBeVisible();
	await screen.getByRole('button', { name: 'Cancel request' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Check status' })).toBeEnabled();
	expect(requests).toEqual([
		{ attempt, continuationId: pending.id },
		{ action: 'cancel', ...pending }
	]);
	expect(opening.read(actor)).toBe(attempt);
});

// An owner label in the World directory can be stale. Neither it nor a new
// OAuth callback authorizes opening without the current role and exact World.
it.each(['owner', 'member'])(
	'rechecks the current %s role before preparing to open a private scene',
	async (status) => {
		const requests = replies(
			Response.json({
				worlds: [{ did: world, displayName: title, status: 'owner', membersOnly: true }]
			}),
			Response.json({ status, members: [], invitations: [] }),
			Response.json({ did: world, access: 'member', sceneRead: 'membersOnly' })
		);

		const screen = await render(MemberPage, props);
		await screen.getByRole('button', { name: 'Show my Worlds and invitations' }).click();
		await screen.getByRole('button', { name: /A private title/ }).click();
		await expect.element(screen.getByRole('button', { name: 'Find scenes' })).toBeVisible();
		const check = screen.getByRole('button', { name: 'Check access to open scenes' });
		const open = screen.getByRole('button', { name: 'Open a scene' });
		await expect.element(open).not.toBeInTheDocument();
		expect(requests).toHaveLength(2);

		if (status === 'member') {
			await expect.element(check).not.toBeInTheDocument();

			return;
		}

		await check.click();
		await expect.element(open).toBeVisible();
		expect(requests.slice(2)).toEqual([{ world, resume: 'play' }]);
	}
);

const next = { epoch: 1, seq: 0 };
const firstPage = { title, places: [{ kind: 'withheld', place: next }], next };

function openComposer(id: string) {
	return render(MemberPage, {
		...props,
		data: {
			...props.data,
			postingAvailable: true,
			pending: { id, purpose: 'post', status: 'ready' }
		}
	});
}

const safety = {
	revision: 'first',
	content: 'show',
	spoilers: 'warn',
	words: [],
	muted: [],
	blocked: []
};

// Safety settings load beside the scene, so their order says nothing about play.
function sceneReplies(...responses: Response[]) {
	const requests = replies(...responses);
	const play = fetch;
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input.endsWith('moderationSafety')) return Response.json(safety);

		return input === '/oauth/players' ? Response.json([]) : play(input, init);
	});

	return requests;
}

// Posting approval can be the first request after a long read. A refusal must
// remove the old page, not leave the reader retrying an expired selection.
it('hides the scene when the read choice expires before enabling posting', async () => {
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'ready' } as const;

	const requests = sceneReplies(
		Response.json(firstPage),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const screen = await render(MemberPage, {
		...props,
		data: { ...props.data, postingAvailable: true, pending }
	});

	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByText(title)).toBeVisible();
	const enable = screen.getByRole('button', { name: 'Enable posting' });
	await enable.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	await expect.element(enable).not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox', { name: 'World DID' })).toBeVisible();
	expect(requests).toEqual([{ id: pending.id }, { action: 'preparePost', ...pending }]);
});

// A read choice can outlive a change in World status. Do not start a consent
// upgrade on history, or keep it disabled once another read shows a live World.
it('only offers to enable posting on live pages of a read choice', async () => {
	const id = crypto.randomUUID();

	const requests = sceneReplies(
		Response.json({ ...firstPage, archived: true }),
		Response.json({ title, places: [] })
	);

	const screen = await render(MemberPage, {
		...props,
		data: {
			...props.data,
			postingAvailable: true,
			pending: { id, purpose: 'read', status: 'ready' }
		}
	});

	await screen.getByRole('button', { name: 'View scene' }).click();
	await expect.element(screen.getByText(/World archived/)).toBeVisible();
	const enable = screen.getByRole('button', { name: 'Enable posting' });
	await expect.element(enable).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Next page' }).click();
	await expect.element(enable).toBeVisible();
	expect(requests).toEqual([{ id }, { id, after: next }]);
});

// An archive during paging must neither discard an unsaved post nor leave it sendable.
it('keeps history and guarded draft text when a posting choice becomes read only', async () => {
	const id = crypto.randomUUID();
	const text = 'Unpublished private post';
	const body = 'Admitted before archiving';

	const post = {
		kind: 'post',
		place: { epoch: 1, seq: 1 },
		body,
		author: world,
		register: 'in-character'
	};

	const requests = sceneReplies(
		Response.json(firstPage),
		Response.json({ title, archived: true, places: [post] }),
		Response.json(firstPage)
	);

	const screen = await openComposer(id);
	await screen.getByRole('button', { name: 'View scene' }).click();
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill(text);
	await screen.getByRole('button', { name: 'Next page' }).click();
	await expect.element(screen.getByText(body)).toBeVisible();
	await expect.element(editor).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Post', exact: true }))
		.not.toBeInTheDocument();
	const draft = screen.getByRole('textbox', { name: 'Your draft text' });
	await expect.element(draft).toHaveAttribute('readonly');
	vi.stubGlobal('confirm', () => false);
	await screen.getByRole('button', { name: 'Back to scenes' }).click();
	await expect.element(draft).toHaveValue(text);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(text);
	await screen.getByRole('button', { name: 'First page' }).click();
	await expect.element(editor).toHaveValue(text);
	expect(requests).toEqual([{ id }, { id, after: next }, { id }]);
});

// A network failure must hide the last page, not act like consent to discard an unsaved post.
it('restores a private draft and roll only after reading the same selection again', async () => {
	const id = crypto.randomUUID();
	const text = 'Unpublished private post';

	const requests = sceneReplies(
		Response.json(firstPage),
		Response.error(),
		Response.json(firstPage)
	);

	const screen = await openComposer(id);
	const view = screen.getByRole('button', { name: 'View scene' });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await view.click();
	await editor.fill(text);
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await screen.getByRole('button', { name: 'Add roll' }).click();
	await screen.getByRole('spinbutton', { name: 'Modifier' }).fill('7');
	await screen.getByRole('button', { name: 'Next page' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	await expect.element(editor).not.toBeInTheDocument();
	vi.stubGlobal('confirm', () => false);
	await screen.getByRole('button', { name: 'Cancel request' }).click();
	await view.click();
	await expect.element(editor).toHaveValue(text);
	await expect
		.element(screen.getByRole('combobox', { name: 'Posting as' }))
		.toHaveValue('out-of-character');
	await expect.element(screen.getByRole('spinbutton', { name: 'Modifier' })).toHaveValue(7);
	expect(requests).toEqual([{ id }, { id, after: next }, { id }]);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(text);
});

// Leaving a tab must not expose yesterday’s byline or auto-send the selected
// character when the player returns. A denied reread still owes the writer their prose.
it('conceals assigned names and preserves only draft text after a failed access recheck', async () => {
	const id = crypto.randomUUID();
	const text = 'An unfinished story';
	const role = { name: birch.name, id: birch.id, author: actor };

	const requests = sceneReplies(
		Response.json({ ...firstPage, memberRoles: [role] }),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const screen = await openComposer(id);
	const view = screen.getByRole('button', { name: 'View scene' });
	await view.click();
	await expect.element(screen.getByText(role.name)).toBeVisible();
	await screen.getByRole('textbox', { name: 'Write a post' }).fill(text);
	switchTabs();
	expect(document.body.textContent).not.toContain(role.name);
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await view.click();
	await expect.element(screen.getByRole('textbox', { name: 'Your draft text' })).toHaveValue(text);
	expect(document.body.textContent).not.toContain(role.name);
	expect(requests).toEqual([{ id }, { id }]);
});

// An expired selection can reject a page turn or the send itself. Neither
// should destroy the writer's only copy or let the old selection send again.
it.each(['paging', 'sending'])(
	'keeps only copyable text after access expires while %s',
	async (step) => {
		const id = crypto.randomUUID();
		const text = 'A private draft after a long pause';

		const requests = sceneReplies(
			Response.json(firstPage),
			Response.json({ error: 'NotFound' }, { status: 404 })
		);

		const screen = await openComposer(id);
		await screen.getByRole('button', { name: 'View scene' }).click();
		await screen.getByRole('textbox', { name: 'Write a post' }).fill(text);
		await screen.getByRole('button', { name: 'Add roll' }).click();
		await screen
			.getByRole('button', { name: step === 'paging' ? 'Next page' : 'Post', exact: true })
			.click();

		const recovered = screen.getByRole('textbox', { name: 'Your draft text' });
		await expect.element(recovered).toHaveValue(text);
		await expect.element(recovered).toHaveAttribute('readonly');
		await expect.element(screen.getByText(title)).not.toBeInTheDocument();
		await expect
			.element(
				screen.getByRole('button', {
					name: /^(View scene|Post|Send the same draft again|Remove roll)$/
				})
			)
			.not.toBeInTheDocument();
		expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(text);

		if (step === 'sending') {
			await expect.element(screen.getByRole('button', { name: 'Check post status' })).toBeVisible();
			await screen.rerender({
				data: {
					...props.data,
					postingAvailable: true,
					session: { did: 'did:plc:cccccccccccccccccccccccc', handle: 'other.example.test' }
				}
			});
			await expect
				.element(screen.getByRole('button', { name: 'Check post status' }))
				.not.toBeInTheDocument();
		} else {
			vi.stubGlobal('confirm', () => false);
			const discard = screen.getByRole('button', { name: 'Discard draft text' });
			await discard.click();
			await expect.element(recovered).toHaveValue(text);
			vi.stubGlobal('confirm', () => true);
			await discard.click();
		}

		await expect.element(recovered).not.toBeInTheDocument();
		await expect
			.element(screen.getByRole('button', { name: 'Show my Worlds and invitations' }))
			.toBeVisible();
		expect(requests).toHaveLength(2);
	}
);

// Losing the page must not turn a retry into a new submission, or offer it before another read.
it('keeps the original send frozen while the private scene is unavailable', async () => {
	const id = crypto.randomUUID();

	const requests = sceneReplies(
		Response.json(firstPage),
		Response.json({ status: 'prepared' }),
		new Response(null, { status: 503 }),
		Response.json(firstPage),
		Response.json({ status: 'admitted', epoch: 1, seq: 1, published: true })
	);

	const screen = await openComposer(id);
	const view = screen.getByRole('button', { name: 'View scene' });
	const retry = screen.getByRole('button', { name: 'Send the same draft again' });
	await view.click();
	await screen.getByRole('textbox', { name: 'Write a post' }).fill('Private draft');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(retry).toBeVisible();
	await screen.getByRole('button', { name: 'Next page' }).click();
	await expect.element(view).toBeVisible();
	await expect.element(retry).not.toBeInTheDocument();
	await view.click();
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toHaveLength(5);
	expect(requests[1]).toMatchObject({ action: 'send', selection: id });
	expect(requests[4]).toEqual(requests[1]);
});

// The account guard covers the page but does not empty it. A late page or the next
// account's data must not fill it again. Only a stale tab still owes the writer a draft.
it.each(['motet:stale-account', 'motet:leaving-account'])(
	'removes the private scene at once on %s and never reopens it',
	async (event) => {
		const id = crypto.randomUUID();
		const text = 'Unpublished private post';
		const body = 'An admitted private post';
		const late = Promise.withResolvers<Response>();
		const post = { kind: 'post', place: next, body, author: world, register: 'in-character' };
		const requests: string[] = [];
		vi.stubGlobal('fetch', async (input: string) => {
			if (input.endsWith('moderationSafety')) return Response.json(safety);

			if (input === '/oauth/players') return Response.json([]);
			requests.push(input);

			return requests.length === 1 ? Response.json({ title, places: [post], next }) : late.promise;
		});

		const screen = await openComposer(id);
		await screen.getByRole('button', { name: 'View scene' }).click();
		await expect.element(screen.getByText(body)).toBeVisible();
		await screen.getByRole('textbox', { name: 'Write a post' }).fill(text);

		vi.stubGlobal('confirm', () => false);
		expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
			false
		);
		await expect.element(screen.getByText(body)).toBeVisible();
		await screen.getByRole('button', { name: 'Next page' }).click();
		expect(requests).toHaveLength(2);

		window.dispatchEvent(new Event(event));
		expect(document.body.textContent).not.toContain(title);
		expect(document.body.textContent).not.toContain(body);
		await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();

		late.resolve(Response.json({ title, places: [post] }));
		await screen.rerender({
			data: {
				...props.data,
				postingAvailable: true,
				pending: { id: crypto.randomUUID(), purpose: 'read', status: 'ready' }
			}
		});
		await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'View scene' }))
			.not.toBeInTheDocument();
		expect(document.body.textContent).not.toContain(title);
		const show = screen.getByRole('button', { name: 'Show draft text' });
		const draft = screen.getByRole('textbox', { name: 'Your draft text' });

		if (event === 'motet:leaving-account') {
			await expect.element(show).not.toBeInTheDocument();

			return;
		}

		await show.click();
		await expect.element(draft).toHaveValue(text);
		await expect.element(draft).toHaveAttribute('readonly');
		window.dispatchEvent(new Event(event));
		await expect.element(draft).not.toBeInTheDocument();
		await expect.element(show).toBeVisible();
	}
);
