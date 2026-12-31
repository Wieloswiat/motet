import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../../../../app.css';
import type { at_motet_pilot_createpost as posts } from '@motet/lexicons';
import { notifyAccounts } from '#lib/components/accounts.js';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { nextTid } from '#lib/tid.js';
import { changeDraft, readDraft } from '../[scene]/public-draft.js';
import NewScene from './+page.svelte';
import SceneCast from '../SceneCast.svelte';
import type { PageProps } from './$types';

const owner = { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'al.test' };
const guest = { did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb', handle: 'bea.test' };
const world = 'did:plc:cccccccccccccccccccccccc';
const scene = '3jzfcijpj2z2a';
const receipt = { scene, uri: `at://${world}/at.motet.pilot.scene/${scene}`, cid: 'bafy-scene' };
const destination = { world, scene, author: owner.did };
const prose = 'On the wharf a single lantern burned.';
const location = { id: '3jzfcijpj2z2b', name: 'The harbour' };
const retired = { id: '3jzfcijpj2z2c', name: 'Old town', archived: true };
const arc = { id: '3jzfcijpj2z2d', name: 'The shipwreck' };

function props(session = owner): PageProps {
	return {
		params: { world },
		form: null,
		data: {
			reader: DEFAULT_PREFERENCES,
			worldReaders: [],
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: true,
			session,
			world: { did: world, config: { locations: [location, retired], arcs: [arc] } },
			returnTo: `/w/${world}/play/new`,
			location: retired.id,
			arc: arc.id
		}
	};
}

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
});

async function draft() {
	const screen = await render(NewScene, props());
	await screen.getByRole('textbox', { name: 'Scene title' }).fill('Night watch');
	await screen.getByRole('textbox', { name: 'Opening post' }).fill(prose);

	return screen;
}

function sceneRequests(...failures: Response[]) {
	const sent: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (!url.includes('openScene')) return Response.json({ accounts: [owner] });
		sent.push(String(init.body));

		return failures.shift() ?? Response.json(receipt);
	});

	return sent;
}

// A cancelled grant must not silently return to a blank form or replay an opening.
it('explains a cancelled renewal before the player starts over', async () => {
	const original = window.location.href;
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
		if (init?.method === 'POST') writes.push(url);

		return Response.error();
	});

	try {
		history.replaceState(history.state, '', '?renewal=cancelled');
		const screen = await render(NewScene, props());
		await expect.element(screen.getByRole('alert')).toHaveTextContent(/weren’t updated/);
		await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeEnabled();
		expect(writes).toEqual([]);
	} finally {
		history.replaceState(history.state, '', original);
	}
});

// A scene can commit after the player leaves. With no draft, Cancel used to
// discard the only operation that could recover it without opening a second one.
it('guards a delayed open and its exact retry even without opening prose', async () => {
	const pending = Promise.withResolvers<Response>();
	const sent: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', async (_input: RequestInfo | URL, init?: RequestInit) => {
		sent.push(String(init?.body));

		if (sent.length === 1) return pending.promise;

		return Response.json({ error: 'Forbidden' }, { status: 403 });
	});
	const screen = await render(NewScene, props());
	const open = screen.getByRole('button', { name: 'Open scene', exact: true });
	const unload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
	await screen.getByRole('textbox', { name: 'Scene title' }).fill('Night watch');
	await open.click();
	await expect.element(screen.getByRole('link', { name: 'Cancel' })).not.toBeInTheDocument();
	expect(unload()).toBe(false);
	pending.resolve(new Response(null, { status: 504 }));
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	await expect.element(screen.getByText(/scene may already be open/)).toBeVisible();
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await open.click();
	await expect.element(open).toBeEnabled();
	expect(sent).toEqual([sent[0], sent[0]]);
	expect(unload()).toBe(false);
});

// Removing the form would lose the receipt. An unguarded handoff could publish new prose.
it('recovers the exact scene opening after archive without offering to publish its prose', async () => {
	const sent = sceneRequests(Response.error());
	const screen = await draft();
	await screen.getByRole('button', { name: 'Open scene' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	const archived = props();
	archived.data.world.config = { ...archived.data.world.config, archived: true };
	await screen.rerender(archived);
	await screen.getByRole('button', { name: 'Retry scene opening' }).click();
	await expect.element(screen.getByRole('heading', { name: /Scene opened/ })).toBeVisible();
	await expect.element(screen.getByText(prose)).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Post', exact: true }))
		.not.toBeInTheDocument();
	expect(sent).toEqual([sent[0], sent[0]]);
});

function card(author: string, name: string) {
	const rkey = nextTid();

	return { name, rkey, uri: `at://${author}/at.motet.pilot.character/${rkey}`, cid: 'bafy-card' };
}

const safety = {
	revision: 'v1',
	muted: [],
	blocked: [],
	words: [],
	content: 'warn',
	spoilers: 'warn'
};

// Checking only names would let a muted phrase in a sheet load its portrait.
// A later mute must also cover the selected label without dropping the assignment.
it('checks World sheets before loading portraits and keeps a hidden selection in the opening', async () => {
	const pending = Promise.withResolvers<Response>();
	const portraits: string[] = [];
	const sent: string[] = [];
	const visible = card(guest.did, 'Marin');
	const hidden = card(guest.did, 'Fern');
	const muted = 'did:web:quiet.test';

	const characters = [
		{ author: owner.did, card: card(owner.did, 'My reef') },
		{ author: guest.did, card: { ...visible, sheet: { affiliation: 'Guild' } } },
		{ author: guest.did, card: { ...hidden, hasPortrait: true, sheet: { affiliation: 'Reef' } } },
		{ author: muted, card: { ...card(muted, 'Scout'), hasPortrait: true } }
	];

	let checks = 0;
	vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
		if (url.includes('getSceneControls'))
			return Response.json({ setCast: false, close: false, characterCast: true });

		if (url.includes('moderationSafety')) {
			checks++;

			return checks === 1
				? pending.promise
				: Response.json({ ...safety, muted: [muted], words: ['reef', 'guild'] });
		}

		if (url.includes('listWorldCharacters')) return Response.json({ characters });

		if (url.includes('getCharacterPortrait')) portraits.push(url);

		if (url.includes('openScene')) sent.push(String(init?.body));

		return Response.error();
	});
	const screen = await draft();
	expect(checks).toBe(0);
	await screen.getByRole('button', { name: 'World characters' }).click();
	await expect.element(screen.getByRole('button', { name: /My reef/ })).toBeVisible();
	await expect.element(screen.getByText(/Marin|Fern|Scout/)).not.toBeInTheDocument();
	pending.resolve(Response.json({ ...safety, muted: [muted], words: ['reef'] }));
	await screen.getByRole('button', { name: /Marin/ }).click();
	await expect.element(screen.getByText(/Fern|Scout/)).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.poll(() => checks).toBe(2);
	await expect.element(screen.getByText('Checking safety settings…')).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: /Remove Hidden character/ }))
		.toBeVisible();
	await expect.element(screen.getByText(/Marin|Fern|Scout/)).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Open scene', exact: true }).click();
	await expect.poll(() => sent.length).toBe(1);
	expect(JSON.parse(sent[0])).toMatchObject({
		cast: [owner.did, guest.did],
		characters: [visible.uri]
	});
	expect(portraits).toEqual([]);
});

// A retry must not use a new op or leak prose in scene metadata. Picking a character
// includes their player only once even if they have other cards in the same World.
it('opens once with multiple roles per player and reviews the opening as the selected character', async () => {
	const own = card(owner.did, 'Marin');
	const others = ['Fern', 'Poppy'].map((name) => card(guest.did, name));
	const sent: string[] = [];
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('getSceneControls'))
			return Response.json({ setCast: false, close: false, characterCast: true });

		if (url.includes('moderationSafety')) return Response.json(safety);

		if (url.includes('listCharacters')) return Response.json({ characters: [own] });

		if (url.includes('listWorldCharacters')) {
			return Response.json({
				characters: others.map((card) => ({ author: guest.did, handle: guest.handle, card }))
			});
		}

		if (url.includes('openScene')) {
			sent.push(String(init?.body));

			if (sent.length === 1) throw new Error('Lost scene receipt');

			if (sent.length === 2) return Response.json({ error: 'Forbidden' }, { status: 403 });

			return Response.json(receipt);
		}

		if (init?.method === 'POST') writes.push(url);

		return Response.json({ accounts: [owner] });
	});
	const screen = await draft();
	const place = screen.getByRole('combobox', { name: 'Location' });
	await expect.element(place).toHaveValue('');
	await expect.element(screen.getByRole('option', { name: retired.name })).not.toBeInTheDocument();
	await place.selectOptions(location.id);
	await screen.getByRole('button', { name: 'World characters' }).click();
	await screen.getByRole('button', { name: /Fern/ }).click();
	await screen.getByRole('button', { name: /Poppy/ }).click();
	await screen.getByRole('button', { name: 'My characters' }).click();
	await screen.getByRole('button', { name: /Marin/ }).click();
	await screen.getByRole('button', { name: 'Move @bea.test up' }).click();
	const open = screen.getByRole('button', { name: 'Open scene', exact: true });
	await open.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	await expect.element(place).toBeDisabled();
	await expect.element(screen.getByRole('radio', { name: 'Free' })).toBeDisabled();
	await expect.element(screen.getByRole('button', { name: 'Move @al.test up' })).toBeDisabled();
	await open.click();
	// A later refusal cannot establish whether the first request opened a scene.
	await expect.element(place).toBeDisabled();
	await open.click();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
	await expect
		.element(screen.getByRole('combobox', { name: 'Character', exact: true }))
		.toHaveValue(own.uri);
	await expect.element(screen.getByRole('option', { name: /Fern|Poppy/ })).not.toBeInTheDocument();
	expect(sent).toEqual([sent[0], sent[0], sent[0]]);
	expect(JSON.parse(sent[0])).toEqual({
		world,
		title: 'Night watch',
		op: expect.any(String),
		cast: [guest.did, owner.did],
		characters: [others[0].uri, others[1].uri, own.uri],
		turnDays: 7,
		location: location.id,
		arc: arc.id
	});
	expect(writes).toEqual([]);
	expect(JSON.stringify(localStorage)).not.toContain(prose);
});

// A scene at its player limit can still take roles for those players.
// A single capacity check either blocks those roles or overfills the cast.
it('allows only existing players’ characters when the cast is full', async () => {
	const cast = [owner.did, ...Array.from({ length: 99 }, (_, i) => `did:web:player${i}.test`)];

	const characters = [
		{ author: owner.did, handle: owner.handle, card: card(owner.did, 'Ivy') },
		{ author: guest.did, handle: guest.handle, card: card(guest.did, 'Fern') }
	];

	vi.stubGlobal('fetch', async () => Response.json({ characters }));

	const screen = await render(SceneCast, {
		getFilters: () => safety,
		actor: owner.did,
		world,
		cast,
		characters: [],
		characterCast: true,
		name: (did: string) => did,
		disabled: false
	});

	await screen.getByRole('button', { name: 'World characters' }).click();
	const extra = screen.getByRole('button', { name: /Fern/ });
	await expect.element(extra).toBeDisabled();
	await screen.getByRole('button', { name: /Ivy/ }).click();
	await expect.element(screen.getByRole('button', { name: /Remove Ivy/ })).toBeVisible();
	await screen.getByRole('button', { name: 'Remove did:web:player0.test from cast' }).click();
	await expect.element(extra).toBeEnabled();
});

// A host downgrade cannot silently turn a character scene into a player-only scene.
it('keeps the assigned opener and prose until the player explicitly removes the role', async () => {
	const sent: string[] = [];
	const rkey = nextTid();
	const uri = `at://${owner.did}/at.motet.pilot.character/${rkey}`;
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('getSceneControls'))
			return Response.json({ setCast: false, close: false, characterCast: true });

		if (url.includes('listCharacters'))
			return Response.json({ characters: [{ name: 'Ivy', uri, rkey, cid: 'card' }] });

		if (url.includes('openScene')) {
			sent.push(String(init.body));

			if (sent.length === 1)
				return Response.json({ error: 'CharacterCastUnavailable' }, { status: 409 });

			return Response.json(receipt);
		}

		return Response.json({ accounts: [owner] });
	});
	const screen = await draft();
	await screen.getByRole('button', { name: 'My characters' }).click();
	await screen.getByRole('button', { name: /Ivy/ }).click();
	const open = screen.getByRole('button', { name: 'Open scene' });
	await open.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/doesn’t support character/);
	await screen.getByRole('button', { name: /Remove Ivy/ }).click();
	await open.click();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
	expect(sent).toHaveLength(2);
	expect(JSON.parse(sent[0])).toMatchObject({ cast: [owner.did], characters: [uri] });
	expect(JSON.parse(sent[1])).toMatchObject({ cast: [owner.did] });
	expect(JSON.parse(sent[1])).not.toHaveProperty('characters');
});

const unpicked = 'did:plc:dddddddddddddddddddddddd';
const invited = 'did:plc:eeeeeeeeeeeeeeeeeeeeeeee';

const roster = {
	status: 'owner',
	membersOnly: false,
	members: [guest.did, unpicked].map((member) => ({ member, revision: 'active' })),
	invitations: [{ member: invited, revision: 'pending' }]
};

// A lookup must not publish the whole roster, send invitations for labeling, or
// overwrite a manual entry. Only the chosen DIDs become part of the opening.
it('opens with just the selected members and the manual player in the chosen order', async () => {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(new Request(new URL(url, window.location.origin), init));

		if (url.endsWith('membership')) return Response.json(roster);

		if (url === '/oauth/players') return Response.json([guest]);

		return Response.error();
	});
	const screen = await draft();
	const manual = 'did:plc:ffffffffffffffffffffffff';
	await screen.getByRole('combobox', { name: 'Add cast member' }).fill(manual);
	expect(requests).toHaveLength(0);
	await screen.getByRole('button', { name: 'Choose from members' }).click();
	const members = screen.getByRole('group', { name: 'World members' });
	const pick = members.getByRole('button', { name: /bea\.test/ });
	await expect.element(pick).toBeVisible();
	await expect.element(members).not.toHaveTextContent(invited);
	await pick.click();
	await expect.element(members).not.toHaveTextContent(guest.did);
	await screen.getByRole('button', { name: 'Move @bea.test up' }).click();
	await screen.getByRole('button', { name: 'Open scene' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	await expect.element(members).not.toBeInTheDocument();
	expect(requests.map(({ url }) => url)).toEqual([
		`${window.location.origin}/xrpc/at.motet.pilot.membership`,
		`${window.location.origin}/oauth/players`,
		`${window.location.origin}/xrpc/at.motet.pilot.openScene`
	]);

	for (const request of requests.slice(0, 2)) {
		expect(request.headers.get('X-Motet-Account')).toBe(owner.did);
	}

	expect(await requests[0].json()).toEqual({
		actor: owner.did,
		world,
		action: 'status',
		membersOnly: false
	});
	expect(await requests[1].json()).toEqual({ action: 'labels', dids: [guest.did, unpicked] });
	expect(await requests[2].json()).toEqual({
		world,
		op: expect.any(String),
		title: 'Night watch',
		cast: [guest.did, owner.did, manual],
		arc: arc.id,
		turnDays: 7
	});
	expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(unpicked);
});

// Returning to a tab must not restore old membership. The next account must
// not see a delayed roster, even if the browser receives it after cancellation.
it('clears members on hide and fences late replies without discarding the opening post', async () => {
	const pending = Promise.withResolvers<Response>();
	let lookups = 0;
	let labels = 0;
	vi.stubGlobal('fetch', async (url: string) => {
		if (url === '/oauth/players') {
			labels++;

			return Response.json([]);
		}

		return ++lookups === 2 ? pending.promise : Response.json(roster);
	});
	const screen = await draft();
	const show = screen.getByRole('button', { name: 'Choose from members' });
	const candidate = screen.getByText(unpicked);
	await show.click();
	await expect.element(candidate).toBeVisible();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(candidate).not.toBeInTheDocument();
	await expect.element(show).not.toBeInTheDocument();
	notifyAccounts([owner]);
	await show.click();
	await expect.element(screen.getByText('Loading members…')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	notifyAccounts([guest, owner]);
	await expect.element(show).not.toBeInTheDocument();
	notifyAccounts([owner, guest]);
	await expect.element(show).toBeVisible();
	pending.resolve(Response.json(roster));
	await new Promise<number>(requestAnimationFrame);
	await expect.element(candidate).not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox', { name: 'Opening post' })).toHaveValue(prose);
	expect(labels).toBe(1);
	expect(lookups).toBe(2);
	await show.click();
	await expect.element(candidate).toBeVisible();
	window.dispatchEvent(new Event('pagehide'));
	expect(document.body.textContent).not.toContain(unpicked);
});

// Falling back automatically would publish a different scene than the player chose.
it('keeps the complete ordered form until the player explicitly opens a Free scene', async () => {
	const requests = sceneRequests(
		Response.json({ error: 'OrderedTurnsUnavailable' }, { status: 409 })
	);

	const screen = await draft();
	const open = screen.getByRole('button', { name: 'Open scene' });
	const pace = screen.getByRole('radio', { name: '3 days' });
	await pace.click();
	await screen.getByRole('combobox', { name: 'Location' }).selectOptions(location.id);
	await screen.getByRole('combobox', { name: 'Add cast member' }).fill(guest.did);
	await open.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Free');
	await expect.element(pace).toBeChecked();
	await expect.element(screen.getByRole('textbox', { name: 'Opening post' })).toHaveValue(prose);
	await screen.getByRole('radio', { name: 'Free' }).click();
	expect(requests).toHaveLength(1);
	await open.click();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);

	const details = {
		world,
		title: 'Night watch',
		cast: [owner.did, guest.did],
		location: location.id,
		arc: arc.id,
		op: expect.any(String)
	};

	const sent = requests.map((body) => JSON.parse(body));
	expect(sent).toEqual([{ ...details, turnDays: 3 }, details]);
	expect(sent[1].op).not.toBe(sent[0].op);
});

// A late refusal cannot rule out a committed opening. A generic conflict
// does not identify a host without turns either.
it.each(['lost reply', 'other conflict'])(
	'keeps the ordered operation pinned after %s',
	async (cause) => {
		const sent = sceneRequests(
			cause === 'lost reply'
				? Response.error()
				: Response.json({ error: 'Conflict' }, { status: 409 }),
			Response.json({ error: 'OrderedTurnsUnavailable' }, { status: 409 })
		);

		const screen = await draft();
		const open = screen.getByRole('button', { name: 'Open scene' });
		const free = screen.getByRole('radio', { name: 'Free' });
		await open.click();
		await expect.element(free).toBeDisabled();
		await open.click();
		await expect.element(free).toBeDisabled();
		await open.click();
		await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
		expect(sent).toEqual([sent[0], sent[0], sent[0]]);
	}
);

// A previously selected pace must not start turns when the final choice is Free.
// A player still in the picker must not disappear on either opening path.
it.each([
	{ choice: 'Free', days: undefined },
	{ choice: 'Two weeks', days: 14 }
])(
	'opens with the final posting choice ($choice) and the complete cast',
	async ({ choice, days }) => {
		const requests = sceneRequests();
		const screen = await draft();
		await screen.getByRole('radio', { name: '3 days' }).click();
		await screen.getByRole('radio', { name: choice }).click();
		await screen.getByRole('combobox', { name: 'Add cast member' }).fill(guest.did);
		await screen.getByRole('button', { name: 'Open scene' }).click();
		await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
		expect(requests.map((body) => JSON.parse(body))).toEqual([
			{
				world,
				op: expect.any(String),
				title: 'Night watch',
				cast: [owner.did, guest.did],
				arc: arc.id,
				...(days && { turnDays: days })
			}
		]);
	}
);

async function openForPosting(
	create: (attempt: number, uri: string) => Response,
	check?: (uri: string) => Response
) {
	const rkey = nextTid();
	const character = `at://${owner.did}/at.motet.pilot.character/${rkey}`;
	const sent: posts.CreatePostInput[] = [];
	const opens: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('openScene')) {
			opens.push(String(init?.body));

			return Response.json(receipt);
		}

		if (url.includes('auth.getSession')) return Response.json(owner);

		if (url.includes('listCharacters'))
			return Response.json({
				characters: [{ name: 'Fern', uri: character, rkey, cid: 'bafy-card' }]
			});

		if (url.includes('createPost')) {
			const request: posts.CreatePostInput = JSON.parse(String(init?.body));
			sent.push(request);

			return create(sent.length, `at://${owner.did}/at.motet.pilot.post/${request.op}`);
		}

		if (check && url.includes('getPostStatus'))
			return check(new URL(url, window.location.href).searchParams.get('uri') ?? '');

		return Response.json({ accounts: [owner] });
	});
	const screen = await draft();
	await screen.getByRole('button', { name: 'Open scene' }).click();

	return { screen, sent, opens, character };
}

// Deleting a character before the first send must not strand the draft or
// silently publish it without a speaker. Only the player can change the byline.
it('lets the opener correct a missing speaker without losing edits or reopening the scene', async () => {
	const { screen, sent, opens, character } = await openForPosting((attempt, uri) => {
		if (attempt === 1) return Response.json({ error: 'NotFound' }, { status: 404 });

		return Response.json({ uri, cid: 'bafy-post', status: 'admitted' });
	});

	await screen.getByRole('button', { name: 'Choose character' }).click();
	const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
	await speaker.selectOptions(character);
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const edited = `${prose}\n\n  Then it went out.`;
	await editor.fill(edited);
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	await post.click();
	await expect.element(screen.getByText(/Post not sent/)).toBeVisible();
	await expect.element(editor).toHaveValue(edited);
	await expect.element(speaker).toHaveValue(character);
	await speaker.selectOptions('');
	expect(sent).toHaveLength(1);
	await post.click();
	await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
	expect(sent).toMatchObject([
		{ ...destination, body: edited, character },
		{ ...destination, body: edited }
	]);
	expect(sent[1].character).toBeUndefined();
	expect(sent[1].op).not.toBe(sent[0].op);
	expect(opens).toHaveLength(1);
});

// A queued send may still publish automatically. Check only the original
// operation, then trust its receipt even if a status check reports a refusal.
it('checks one queued opening and never releases a received post for resubmission', async () => {
	let checks = 0;

	const { screen, sent, opens } = await openForPosting(
		(attempt, uri) =>
			attempt === 1
				? Response.json({ error: 'PublicPostQueued' }, { status: 503 })
				: Response.json({ uri, cid: 'bafy-post', status: 'pending' }),
		(uri) =>
			++checks === 1
				? Response.json({ error: 'PublicPostNotSent' }, { status: 409 })
				: Response.json({ uri, cid: 'bafy-post', status: 'admitted' })
	);

	const post = screen.getByRole('button', { name: 'Post', exact: true });
	await post.click();
	await expect.element(screen.getByText(/may retry automatically/)).toBeVisible();
	await expect.element(post).not.toBeInTheDocument();
	expect(sent).toHaveLength(1);
	await screen.getByRole('button', { name: 'Check queued post' }).click();
	const check = screen.getByRole('button', { name: 'Check admission' });
	await check.click();
	await expect.element(screen.getByText(/Could not confirm admission/)).toBeVisible();
	await check.click();
	await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
	expect(sent).toEqual([sent[0], sent[0]]);
	expect(opens).toHaveLength(1);
});

// Only the durable refusal ends an operation. Retrying an ordinary closure or a lost
// reply with a new key could publish the same opening twice.
it.each(['first send', 'retry'])(
	'prepares an unsent opening on %s without sending it',
	async (when) => {
		const { screen, sent, opens } = await openForPosting((attempt, uri) => {
			if (when === 'retry') {
				if (attempt === 1) return Response.json({ error: 'PublicPostNotSent' }, { status: 503 });

				if (attempt === 2) return Response.json({ error: 'PublicPostingClosed' }, { status: 409 });
			}

			if (attempt === (when === 'retry' ? 3 : 1))
				return Response.json({ error: 'PublicPostNotSent' }, { status: 409 });

			return Response.json({ uri, cid: 'bafy-post', status: 'admitted' });
		});

		const post = screen.getByRole('button', { name: 'Post', exact: true });
		await post.click();

		if (when === 'retry') {
			const retry = screen.getByRole('button', { name: 'Retry same post' });
			await retry.click();
			await expect.element(screen.getByText(/Wait for the World to reopen/)).toBeVisible();
			await expect.element(post).not.toBeInTheDocument();
			await retry.click();
		}

		await screen.getByRole('button', { name: 'Prepare new attempt' }).click();
		await expect.element(post).toBeEnabled();
		await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
		expect(sent).toEqual(when === 'retry' ? [sent[0], sent[0], sent[0]] : [sent[0]]);
		expect(readDraft(destination)).toBeNull();
		await post.click();
		await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
		expect(sent.at(-1)).toMatchObject({ ...destination, body: prose });
		expect(sent.at(-1)?.op).not.toBe(sent[0].op);
		expect(opens).toHaveLength(1);
	}
);

// A lost createPost response cannot turn retry into a second post or scene. An
// admission for another CID must not clear the exact draft the player saved.
it('replays only the original post and keeps the draft until its exact version is admitted', async () => {
	let checks = 0;

	const { screen, sent, opens } = await openForPosting(
		(attempt, uri) => {
			if (attempt === 1) throw new Error('Lost response');

			if (attempt === 2) return Response.json({ error: 'NotFound' }, { status: 404 });

			return Response.json({ uri, cid: 'bafy-first', status: 'pending' });
		},
		(uri) => {
			checks++;

			return Response.json({
				uri,
				cid: checks === 1 ? 'bafy-other' : 'bafy-first',
				status: 'admitted'
			});
		}
	);

	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.element(screen.getByText('Draft saved in this browser.')).toBeVisible();
	const saved = readDraft(destination);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	const retry = screen.getByRole('button', { name: 'Retry same post' });
	await retry.click();
	// A subsequent 404 cannot unlock a possibly published version. Leave a copyable text view.
	await expect.element(retry).toBeEnabled();
	await expect.element(screen.getByText(prose)).toBeVisible();
	await expect
		.element(screen.getByRole('textbox', { name: 'Write a post' }))
		.not.toBeInTheDocument();
	await retry.click();
	const check = screen.getByRole('button', { name: 'Check admission' });
	await check.click();
	await expect.element(screen.getByText(/Could not confirm admission/)).toBeVisible();
	expect(readDraft(destination)).toEqual(saved);
	await check.click();
	await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
	await expect.poll(() => readDraft(destination)).toBeNull();
	expect(sent).toEqual([sent[0], sent[0], sent[0]]);
	expect(sent[0]).toMatchObject({ ...destination, op: saved?.draft.op, body: prose });
	expect(opens).toHaveLength(1);
});

// A cookie switch between opening and posting must not seed the next writer’s
// composer or overwrite an existing local draft on return to the opener.
it('rechecks the opener before handing off prose and never replaces an existing draft', async () => {
	await changeDraft(
		destination,
		null,
		{ body: 'Earlier copy', register: 'in-character', op: nextTid() },
		new AbortController().signal
	);
	let active = guest;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('openScene') ? receipt : { accounts: [active] })
	);
	const screen = await draft();
	await screen.getByRole('button', { name: 'Open scene' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Check your account');
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await expect.element(editor).not.toBeInTheDocument();
	active = owner;
	await screen.getByRole('button', { name: 'Check account' }).click();
	await expect.element(editor).toHaveValue(prose);
	await screen.rerender(props(guest));
	await expect.element(screen.getByRole('textbox', { name: 'Opening post' })).toHaveValue('');
	await expect.element(editor).not.toBeInTheDocument();
	expect(readDraft(destination)?.draft.body).toBe('Earlier copy');
});
