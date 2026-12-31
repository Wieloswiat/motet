import type { at_motet_pilot_getscene as api } from '@motet/lexicons';
import type { Subscription } from '#lib/inbox/client.js';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import AccountGuard from '#lib/components/AccountGuard.svelte';
import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
import { rememberWorld } from '#lib/world-creation/receipt.js';
import { changeDraft, draftKey, readDraft } from './w/[world]/play/[scene]/public-draft.js';
import { setPlace } from './w/[world]/play/reading.js';
import '../app.css';
import HomePage from './+page.svelte';
import WorldCards from './WorldCards.svelte';
import WorldSearch from './WorldSearch.svelte';

const empty = {
	session: null,
	offerSignup: false,
	memberPlayEnabled: true,
	yours: null,
	discover: { worlds: [] }
};

const session = { did: 'did:plc:reader', handle: 'reader.example.net' };
const origin = { author: session.did, world: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', scene: 'winter' };

const safety = {
	revision: 'v1',
	muted: [],
	blocked: [],
	words: [],
	content: 'warn',
	spoilers: 'warn'
};

function signedIn(
	subscriptions: Pick<Subscription, 'world' | 'worldName' | 'following'>[] = [],
	scene?: api.GetSceneOutput,
	active = () => session
) {
	const requests: Request[] = [];
	const pages: (Response | Promise<Response>)[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		const request = new Request(new URL(url, location.origin), init);
		requests.push(request);

		if (url === '/oauth/accounts') return Response.json({ accounts: [active()] });

		if (url.endsWith('.moderationSafety')) return Response.json(safety);

		if (url.endsWith('.inboxSettings')) return Response.json({ actor: session.did, subscriptions });

		if (url.endsWith('.listMemberWorlds')) return pages.shift() ?? Response.error();

		if (scene && url.includes('.getScene?')) return Response.json(scene);

		return Response.error();
	});

	return { requests, pages };
}

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.removeItem(draftKey(origin));
	localStorage.removeItem(`motet.publicPlaces.v1:${session.did}`);
	localStorage.removeItem(`motet.created.v1:${session.did}`);
	localStorage.removeItem('motet.recentWorlds.v1');
});

describe('Motet home page', () => {
	// New readers should see real actions, not demo Worlds or gallery routes.
	it('offers a real start action when there are no public Worlds', async () => {
		const screen = await render(HomePage, { data: empty });
		await expect.element(screen.getByText('No public Worlds yet.')).toBeVisible();
		await expect
			.element(screen.getByRole('link', { name: 'Start a World' }))
			.toHaveAttribute('href', '/new-world');
		expect(document.querySelector('a[href^="/design"], a[href^="/play/continue"]')).toBeNull();
		expect(document.body.textContent).not.toContain('The Gilded Reach');
	});

	// A guest link must not start signup on a GET or send invite codes to another origin.
	it('takes an invited guest to the local signup form without starting OAuth', async () => {
		const screen = await render(HomePage, { data: { ...empty, offerSignup: true } });
		await expect
			.element(screen.getByRole('link', { name: 'Use an invite code' }))
			.toHaveAttribute('href', '/sign-in#signup');
		await expect.element(screen.getByRole('link', { name: 'Start a World' })).toBeVisible();
	});

	// Device history isn't membership. A directory outage must not remove recent or member navigation.
	it('keeps visited Worlds in visit order and offers a separate member entry during a directory outage', async () => {
		signedIn();
		recordRecentWorld({
			did: 'did:plc:amber',
			handle: 'amber.example.net',
			displayName: 'Amber Keep'
		});
		recordRecentWorld({
			did: 'did:plc:zelda',
			handle: 'zelda.example.net',
			displayName: 'Zelda Reach'
		});

		const screen = await render(HomePage, {
			data: {
				session,
				memberPlayEnabled: true,
				offerSignup: false,
				discover: null,
				yours: { worlds: [] }
			}
		});

		const links = screen.getByRole('region', { name: 'Recent Worlds' }).getByRole('link');
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Azelda');
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Aamber');
		await expect
			.element(screen.getByRole('link', { name: 'Your Worlds and invitations' }))
			.toHaveAttribute('href', '/play/continue');
		await expect
			.element(screen.getByRole('alert'))
			.toHaveTextContent('Couldn’t load public Worlds');
		await expect.element(screen.getByText('No public Worlds yet.')).not.toBeInTheDocument();
	});

	// A title alone makes two recent visits indistinguishable, even when the links differ.
	it('distinguishes recent Worlds with the same name by their addresses', async () => {
		const addresses = ['amber.example.net', 'amber.example.org'];

		// Earlier visits used a handle instead of a DID for the destination.
		localStorage.setItem(
			'motet.recentWorlds.v1',
			JSON.stringify(addresses.map((actor) => ({ actor, name: 'Amber Keep' })))
		);

		const screen = await render(HomePage, { data: empty });
		const recent = screen.getByRole('region', { name: 'Recent Worlds' });

		for (const address of addresses) {
			const link = recent.getByRole('link', { name: address });
			await expect.element(link.getByText('Amber Keep')).toBeVisible();
			await expect.element(link).toHaveAttribute('href', `/w/${address}`);
			await expect.element(link.getByText(address)).toBeVisible();
		}
	});

	// Old invalid addresses cannot be recovered, but an identity change must
	// neither erase unrelated visits nor redirect the reader to a new owner.
	it('pins visits to the original World as a handle moves', async () => {
		const handle = 'amber.example.net';
		localStorage.setItem(
			'motet.recentWorlds.v1',
			JSON.stringify([
				{ actor: null, name: 'bad entry' },
				{ actor: '../admin', name: 'bad link' },
				{ actor: 'handle.invalid', name: 'handle.invalid' },
				{ actor: handle, name: 'Old name' },
				{ actor: 'unrelated.example.net', name: 'Another World' }
			])
		);
		recordRecentWorld({ did: 'did:plc:first', handle });
		recordRecentWorld({ did: 'did:plc:second', handle, displayName: 'x'.repeat(33_000) });
		const screen = await render(HomePage, { data: empty });
		const links = screen.getByRole('region', { name: 'Recent Worlds' }).getByRole('link');
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Asecond');
		await expect.element(links.nth(0)).toHaveTextContent(handle);
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Afirst');
		await expect.element(links.nth(1)).not.toHaveTextContent(handle);
		await expect.element(links.nth(1)).toHaveTextContent('did:plc:first');
		await expect.element(links.nth(2)).toHaveAttribute('href', '/w/unrelated.example.net');
		expect(links.elements()).toHaveLength(3);
		expect(document.body.textContent).not.toContain('handle.invalid');
	});

	// The relay uses the same sentinel for every unresolved handle, including unrelated groups.
	it('keeps unlabelled groups out of Discover but leaves admitted Worlds reachable by ID', async () => {
		signedIn();

		const groups = [
			{ did: 'did:plc:spring', handle: 'handle.invalid' },
			{ did: 'did:plc:autumn', handle: 'HANDLE.INVALID', displayName: '  ' }
		];

		const worlds = [
			...groups,
			{ did: 'did:plc:winter', displayName: 'Winter', handle: 'handle.invalid' },
			{ did: 'did:plc:summer', handle: 'summer.example.net' }
		];

		const screen = await render(HomePage, {
			data: {
				...empty,
				session,
				discover: { worlds },
				yours: { worlds: groups }
			}
		});

		const discover = screen.getByRole('region', { name: 'Discover' });
		await expect.element(discover.getByRole('link', { name: /Winter/ })).toBeVisible();
		await expect.element(discover.getByRole('link', { name: 'summer.example.net' })).toBeVisible();
		const posted = screen.getByRole('region', { name: 'Worlds with your public posts' });

		for (const { did } of groups) {
			await expect.element(discover.getByText(did)).not.toBeInTheDocument();
			await expect
				.element(posted.getByRole('link', { name: did }))
				.toHaveAttribute('href', `/w/${encodeURIComponent(did)}`);
		}

		expect(document.body.textContent).not.toMatch(/handle\.invalid/i);
	});

	// A non-unique or reassigned handle must not send both cards to the same World.
	it('links each public World by DID even if the labels match', async () => {
		const worlds = ['did:plc:first', 'did:plc:second'].map((did) => ({
			did,
			displayName: 'Amber Keep',
			handle: 'amber.example.net'
		}));

		const screen = await render(HomePage, { data: { ...empty, discover: { worlds } } });
		const links = screen.getByRole('link', { name: /Amber Keep/ });
		await expect.element(links.nth(0)).toHaveAttribute('href', '/w/did%3Aplc%3Afirst');
		await expect.element(links.nth(1)).toHaveAttribute('href', '/w/did%3Aplc%3Asecond');
	});
});

// A one-shot leave handler would either strand Home or expose the original player on a later switch.
it('restores personal and public shelves only for the verified player, including after Back', async () => {
	let active = { did: 'did:plc:other', handle: 'other.example.net' };
	signedIn([], undefined, () => active);
	const guard = await render(AccountGuard, { active: session.did });

	const screen = await render(HomePage, {
		data: {
			...empty,
			session,
			yours: { worlds: [{ did: origin.world, displayName: 'North' }] },
			discover: { worlds: [{ did: 'did:plc:south', displayName: 'South' }] }
		}
	});

	const personal = screen.getByText('North', { exact: true });
	const discover = screen.getByText('South', { exact: true });
	await expect.element(personal).toBeVisible();
	await expect.element(discover).toBeVisible();

	window.dispatchEvent(new Event('motet:stale-account'));
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	const check = dialog.getByRole('button', { name: 'Check again' });
	await check.click();
	await expect.element(dialog.getByRole('alert')).toBeVisible();
	await expect.element(personal).not.toBeInTheDocument();
	await expect.element(discover).not.toBeInTheDocument();

	active = session;
	await check.click();
	await expect.element(personal).toBeVisible();
	await expect.element(discover).toBeVisible();
	window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }));
	await expect.element(personal).not.toBeInTheDocument();
	await expect.element(discover).not.toBeInTheDocument();
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	await expect.element(personal).toBeVisible();
	await expect.element(discover).toBeVisible();
});

// A global slash handler must not eat the same key while editing a search term.
it('focuses World search from the keyboard without stealing slashes while typing', async () => {
	const screen = await render(WorldSearch, { query: '' });
	const input = screen.getByRole('searchbox', { name: 'Search Worlds' });
	await userEvent.keyboard('/');
	await expect.element(input).toHaveFocus();
	await userEvent.keyboard('Night/Day');
	await expect.element(input).toHaveValue('Night/Day');
});

// A recruitment notice alone cannot override invitation-only policy, expiry or a zero player limit.
it('intersects genre, language and active recruitment and restores all cards after clearing', async () => {
	const worlds = [
		{
			did: 'did:plc:first',
			displayName: 'North',
			joinPolicy: 'approval',
			config: { genre: 'Fantasy', language: 'pl', recruiting: { notice: 'Find a route home.' } }
		},
		{
			did: 'did:plc:second',
			displayName: 'South',
			joinPolicy: 'open',
			config: { genre: 'Mystery', language: 'en' }
		},
		{
			did: 'did:plc:third',
			displayName: 'East',
			joinPolicy: 'invite',
			config: { genre: 'Fantasy', language: 'en', recruiting: { notice: 'Old notice' } }
		},
		{
			did: 'did:plc:fourth',
			displayName: 'West',
			joinPolicy: 'approval',
			config: {
				genre: 'Fantasy',
				language: 'en',
				recruiting: { closesAt: '2000-01-01T00:00:00Z', notice: 'Expired notice' }
			}
		},
		{
			did: 'did:plc:fifth',
			displayName: 'Southwest',
			joinPolicy: 'open',
			config: {
				genre: 'Fantasy',
				language: 'en',
				recruiting: { seats: 0, notice: 'No seats notice' }
			}
		}
	];

	const screen = await render(HomePage, { data: { ...empty, discover: { worlds } } });
	await screen.getByRole('button', { name: 'Recruiting' }).click();

	const cards = screen
		.getByRole('region', { name: 'Discover' })
		.getByRole('link', { name: /North|South|West|East/ });

	expect(cards.elements()).toHaveLength(2);
	await screen.getByRole('button', { name: 'Fantasy' }).click();
	await expect.element(screen.getByText('Find a route home.')).toBeVisible();
	await screen.getByRole('combobox', { name: 'Languages' }).click();
	await screen.getByRole('option', { name: 'English' }).click();
	await screen.getByRole('heading', { name: 'Discover' }).click();
	await expect.element(screen.getByText('No Worlds match these filters.')).toBeVisible();
	await screen.getByRole('button', { name: 'Clear filters' }).click();
	expect(cards.elements()).toHaveLength(worlds.length);
	await expect
		.element(screen.getByText(/Old notice|Expired notice|No seats notice/))
		.not.toBeInTheDocument();
});

// A saved public place can coincide with a local draft. Neither the draft nor a spoiler belongs on Home.
it('keeps the draft and the scene link after removing the saved place, without sending prose', async () => {
	const { world, scene } = origin;
	const place = { seq: 7, epoch: 3 };
	setPlace(session.did, world, scene, place);
	const draft = { op: '3lmw35fjjxx2j', body: 'Private until sent', register: 'in-character' };
	await changeDraft(origin, null, draft, new AbortController().signal);

	const { requests } = signedIn([], {
		world: { did: world, displayName: 'North' },
		scene: {
			uri: `at://${world}/at.motet.pilot.scene/${scene}`,
			cid: 'version',
			value: {
				$type: 'at.motet.pilot.scene',
				title: 'Nightfall',
				state: 'open',
				cast: [],
				openedBy: session.did
			}
		},
		posts: [
			{
				author: 'did:plc:writer',
				uri: 'at://did:plc:writer/at.motet.pilot.post/post',
				cid: 'postversion',
				admission: { uri: `at://${world}/at.motet.pilot.admission/place`, cid: 'admissionversion' },
				place,
				value: {
					$type: 'at.motet.pilot.post',
					world,
					scene,
					body: 'The answer',
					register: 'in-character',
					createdAt: '2026-01-01T00:00:00Z',
					labels: { values: [{ val: 'spoiler' }] }
				}
			}
		]
	});

	const screen = await render(HomePage, { data: { ...empty, session, yours: { worlds: [] } } });
	const link = screen.getByRole('link', { name: /Nightfall/ });
	const path = `/w/${encodeURIComponent(world)}/play/${scene}`;
	await expect.element(link).toHaveAttribute('href', `${path}?from=3:7`);
	await expect.element(link).toHaveTextContent('Draft');
	expect(document.body.textContent).not.toMatch(/The answer|Private until sent/);
	const publicRequests = requests.filter((r) => r.url.includes('.getScene?'));
	expect(publicRequests.map((r) => r.credentials)).toEqual(['omit']);

	for (const request of requests) {
		expect(request.url).not.toContain('Private');
		expect(await request.text()).not.toContain(draft.body);
	}

	await screen.getByRole('button', { name: 'Remove saved place' }).click();
	await expect.element(link).toHaveAttribute('href', path);
	expect(readDraft(origin)?.draft.body).toBe(draft.body);
});

// A saved handle can move; a watch override, a post and starting the World do not imply membership.
it('merges personal cards by DID, ignores notification overrides and clears them on account change', async () => {
	const did = origin.world;
	rememberWorld(session.did, { did, handle: 'old.example.net' });

	const { requests, pages } = signedIn([
		{ world: did, following: true, worldName: 'North' },
		{ world: 'did:plc:ignored', following: false, worldName: 'Hidden' }
	]);

	const screen = await render(HomePage, {
		data: {
			...empty,
			session,
			yours: {
				worlds: [
					{ did, displayName: 'North', handle: 'new.example.net', config: { archived: true } }
				]
			}
		}
	});

	const personal = screen.getByRole('region', { name: 'Your Worlds', exact: true });
	const card = personal.getByRole('link', { name: /Watching/ });
	await expect.element(card).toHaveAttribute('href', `/w/${encodeURIComponent(did)}`);
	await expect.element(card).toHaveTextContent('Started here');
	await expect.element(card).toHaveTextContent('Public posts');
	expect(document.body.textContent).not.toMatch(/old.example.net|Hidden/);
	expect(
		requests.find((r) => r.url.endsWith('.inboxSettings'))?.headers.get('X-Motet-Account')
	).toBe(session.did);
	const manage = personal.getByRole('link', { name: /Manage/ });
	await expect.element(manage).not.toBeInTheDocument();
	expect(requests.some((r) => r.url.endsWith('.listMemberWorlds'))).toBe(false);

	const invited = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const member = 'did:plc:cccccccccccccccccccccccc';
	pages.push(
		Response.json({
			worlds: [
				{ did, membersOnly: false, status: 'owner' },
				{ did: invited, membersOnly: false, status: 'invited', handle: 'old.example.net' },
				{ did: member, membersOnly: false, status: 'member', displayName: 'North' }
			]
		})
	);
	await personal.getByRole('button', { name: 'Show memberships and invitations' }).click();
	await expect.element(card).toHaveTextContent('Owner');
	await expect.element(card).toHaveTextContent('Archived');
	await expect.element(card).toHaveTextContent('Public posts');
	await expect.element(manage).toHaveAttribute('href', `/w/${encodeURIComponent(did)}/manage`);
	await expect
		.element(personal.getByRole('link', { name: /Invitation/ }))
		.toHaveAttribute('href', `/w/${encodeURIComponent(invited)}/members`);
	await expect
		.element(personal.getByRole('link', { name: /Public · Member/ }))
		.toHaveAttribute('href', `/w/${encodeURIComponent(member)}`);
	expect(personal.getByRole('link', { name: /Owner/ }).elements()).toHaveLength(1);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(card).not.toBeInTheDocument();
});

const hiddenWorld = {
	did: 'did:plc:dddddddddddddddddddddddd',
	displayName: 'Midnight Court',
	membersOnly: true,
	status: 'owner'
};

// A cursor can follow an empty page. Neither its contents nor a private owner link
// may turn into a public URL, a saved shortcut or the next account's shelf.
it.each([
	'motet:changing-account',
	'motet:account-check-failed',
	'motet:stale-account',
	'motet:leaving-account',
	'pagehide'
])(
	'keeps private membership off public routes and clears it synchronously on %s',
	async (event) => {
		const { requests, pages } = signedIn();
		const cursor = 'opaque-continuation';
		pages.push(Response.json({ worlds: [], cursor }), Response.json({ worlds: [hiddenWorld] }));
		const screen = await render(HomePage, { data: { ...empty, session, yours: { worlds: [] } } });
		await screen.getByRole('button', { name: 'Show memberships and invitations' }).click();
		await screen.getByRole('button', { name: 'Load more' }).click();
		const link = screen.getByRole('link', { name: /Midnight Court/ });
		await expect.element(link).toHaveAttribute('href', '/play/continue');
		await expect.element(link).toHaveTextContent('Members only · Owner');
		await expect.element(screen.getByRole('link', { name: /Manage/ })).not.toBeInTheDocument();
		expect(document.body.textContent).not.toContain(hiddenWorld.did);

		const reads = requests.filter((r) => r.url.endsWith('.listMemberWorlds'));
		expect(await Promise.all(reads.map((r) => r.json()))).toEqual([{}, { cursor }]);

		for (const request of reads) {
			expect(request.headers.get('X-Motet-Account')).toBe(session.did);
			expect(request.cache).toBe('no-store');
		}

		const outside = JSON.stringify([
			localStorage,
			sessionStorage,
			history.state,
			location.href,
			...requests.map((r) => r.url),
			...Array.from(document.links, (a) => a.href)
		]);

		for (const value of [hiddenWorld.did, hiddenWorld.displayName, cursor]) {
			expect(outside).not.toContain(value);
			expect(outside).not.toContain(encodeURIComponent(value));
		}

		window.dispatchEvent(new Event(event));
		expect(document.body.textContent).not.toContain(hiddenWorld.displayName);
	}
);

// All private cards share one bare URL. Selecting by name or by that URL would open the wrong World.
it('opens only the chosen private card and replaces its stale public shortcut', async () => {
	const chosen: string[] = [];

	const invite = {
		...hiddenWorld,
		did: origin.world,
		status: 'invited',
		handle: 'east.example.net'
	};

	const screen = await render(WorldCards, {
		worlds: [{ did: origin.world, displayName: 'Old name' }],
		memberships: [hiddenWorld, invite],
		onprivate: (world) => chosen.push(world)
	});

	const card = screen.getByRole('link', { name: /east\.example\.net/ });
	await expect.element(card).toHaveAttribute('href', '/play/continue');
	await expect.element(screen.getByText('Old name')).not.toBeInTheDocument();
	await card.hover();
	expect(chosen).toEqual([]);
	await card.click();
	expect(chosen).toEqual([origin.world]);
});

// A last-wins merge of conflicting roles could put a members-only DID in a public link.
it('refuses a directory that also calls the same private World public', async () => {
	const { pages } = signedIn();
	pages.push(Response.json({ worlds: [hiddenWorld, { ...hiddenWorld, membersOnly: false }] }));
	const screen = await render(HomePage, { data: { ...empty, session, yours: { worlds: [] } } });
	await screen.getByRole('button', { name: 'Show memberships and invitations' }).click();
	await expect.element(screen.getByText('Couldn’t load memberships.')).toBeVisible();
	await expect.element(screen.getByText(hiddenWorld.displayName)).not.toBeInTheDocument();
	expect(Array.from(document.links, (link) => decodeURIComponent(link.href)).join()).not.toContain(
		hiddenWorld.did
	);
});

// Closing an in-flight check must not let a late page replace the next permission request.
it('never auto-loads a hidden directory or restores cancelled memberships during renewal', async () => {
	const { requests, pages } = signedIn();
	const late = Promise.withResolvers<Response>();
	pages.push(late.promise, Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const data = { ...empty, session, yours: { worlds: [] } };
	const screen = await render(HomePage, { data: { ...data, memberPlayEnabled: false } });
	const show = screen.getByRole('button', { name: 'Show memberships and invitations' });
	await expect.element(show).not.toBeInTheDocument();
	await screen.rerender({ data });
	await expect.element(show).toBeVisible();
	expect(requests.some((r) => r.url.endsWith('.listMemberWorlds'))).toBe(false);
	await show.click();
	await screen.getByRole('button', { name: 'Cancel' }).click();
	await show.click();
	late.resolve(Response.json({ worlds: [hiddenWorld] }));
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(screen.getByText(hiddenWorld.displayName)).not.toBeInTheDocument();
});
