import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import AccountGuard from '#lib/components/AccountGuard.svelte';
import WorldSwitcher from '#lib/components/WorldSwitcher.svelte';
import Home from '../../routes/+page.svelte';
import Inbox from '../../routes/inbox/Inbox.svelte';
import '../../app.css';

const actor = 'did:plc:reader';
const session = { did: actor, handle: 'reader.example.net' };

const data = {
	session,
	memberPlayEnabled: true,
	offerSignup: false,
	yours: { worlds: [] },
	discover: { worlds: [] }
};

function member(id: string, displayName: string) {
	return { did: `did:plc:${id.repeat(24)}`, displayName, status: 'member', membersOnly: true };
}

const north = member('a', 'Winter Court');
const south = member('b', 'Summer Court');
const invite = { ...member('c', 'Spring Court'), status: 'invited' };

const scene = {
	choice: 'b'.repeat(64),
	code: 'ACBD012345',
	label: 'Deep Snow',
	yourTurn: false,
	unread: true
};

const turn = {
	choice: 'c'.repeat(64),
	code: 'ACBD012346',
	yourTurn: true,
	unread: false,
	dueAt: '2027-01-03T08:00:00Z'
};

function replies(...pages: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	const words: string[] = [];
	const blocked: string[] = [];
	const publicActivity = Promise.withResolvers<Response>();
	const writes: string[] = [];
	const marks: Response[] = [];
	const inbox = { cursor: '' };

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('.moderationSafety'))
			return Response.json({
				revision: 'v1',
				words,
				blocked,
				muted: [],
				content: 'warn',
				spoilers: 'warn'
			});

		if (url.endsWith('.inboxSettings')) return Response.json({ actor, subscriptions: [] });

		if (url.endsWith('.listActivity')) return publicActivity.promise;

		if (url.endsWith('.inboxRead')) {
			writes.push(String(init.body));

			return marks.shift() ?? Response.json({ actor, ok: true });
		}

		if (url.includes('.inbox?'))
			return Response.json({
				actor,
				counts: { all: writes.length ? 0 : 1 },
				items: [],
				cursor: inbox.cursor
			});

		if (url.includes('.listMyWorlds')) return Response.json({ worlds: [] });

		requests.push(new Request(new URL(url, location.origin), init));

		return pages.shift() ?? Response.error();
	});

	return { requests, words, blocked, writes, marks, inbox };
}

function expectPrivate(requests: Request[], values: string[]) {
	for (const request of requests) {
		expect(request.method).toBe('POST');
		expect(request.cache).toBe('no-store');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
	}

	const outside = JSON.stringify([
		localStorage,
		sessionStorage,
		history.state,
		location.href,
		...requests.map((request) => request.url),
		...Array.from(document.links, (link) => link.href)
	]);

	for (const value of values) {
		expect(outside).not.toContain(value);
		expect(outside).not.toContain(encodeURIComponent(value));
	}
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	localStorage.clear();
});

const automatic = page.getByRole('switch', { name: /Show private activity automatically/ });
const manual = page.getByRole('button', { name: 'Check private activity' });
const unread = page.getByRole('button', { name: /Deep Snow.*Unread posts/ });

// A device-wide switch would opt in the next player. Replaying a cached page would show a stale World.
it('checks Home and Inbox afresh for only the consenting player, without choosing a scene', async () => {
	await page.viewport(320, 640);

	const { requests, blocked } = replies(
		Response.json({ worlds: [north] }),
		Response.json({ actor, world: north.did, entries: [scene] }),
		Response.json({ worlds: [north, south] }),
		Response.json({ actor, world: south.did, entries: [turn] })
	);

	const home = await render(Home, { data });
	await automatic.click();
	await expect.element(unread).toBeVisible();
	const region = home.getByRole('region', { name: 'Private activity' }).element();
	expect(region.scrollWidth).toBeLessThanOrEqual(region.clientWidth);
	await home.unmount();
	const other = { did: 'did:plc:other', handle: 'other.example.net' };
	const guest = await render(Home, { data: { ...data, session: other } });
	await expect.element(automatic).toHaveAttribute('aria-checked', 'false');
	await expect.element(manual).toBeVisible();
	expect(requests).toHaveLength(2);
	await guest.unmount();

	blocked.push(north.did);
	const inbox = await render(Inbox, { did: actor, memberPlayEnabled: true });
	await expect
		.element(inbox.getByRole('button', { name: /Unnamed scene.*Your turn/ }))
		.toBeVisible();
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court/);
	expect(await Promise.all(requests.map((request) => request.json()))).toEqual([
		{},
		{ actor, world: north.did, action: 'list' },
		{},
		{ actor, world: south.did, action: 'list' }
	]);

	expectPrivate(requests, [
		actor,
		north.did,
		south.did,
		north.displayName,
		scene.choice,
		scene.code,
		scene.label
	]);

	await automatic.click();
	await expect.element(manual).toBeVisible();
	expect(document.body.textContent).not.toContain(south.displayName);
	await inbox.unmount();
	await render(Home, { data });
	await expect.element(automatic).toHaveAttribute('aria-checked', 'false');
	expect(requests).toHaveLength(4);
});

// Revocation can race a response. Waiting only for the storage event lets a late scene slip through.
it('drops an automatic batch if storage becomes invalid during a read and never restarts it from another tab', async () => {
	const waiting = Promise.withResolvers<Response>();
	const { requests } = replies(Response.json({ worlds: [north, invite] }), waiting.promise);
	await render(Home, { data });
	const saved = Object.keys(localStorage);
	await automatic.click();
	await expect.element(page.getByRole('button', { name: /Spring Court/ })).toBeVisible();
	const key = Object.keys(localStorage).find((key) => !saved.includes(key));

	if (!key) throw new Error('No preference saved');
	const value = localStorage.getItem(key);

	if (value === null) throw new Error('Missing preference');
	localStorage.setItem(key, 'corrupt');
	waiting.resolve(Response.json({ actor, world: north.did, entries: [scene] }));
	await expect.element(automatic).toHaveAttribute('aria-checked', 'false');
	await expect.element(manual).toBeVisible();
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court|Spring Court/);
	localStorage.setItem(key, value);
	window.dispatchEvent(new StorageEvent('storage', { key, newValue: value }));
	await expect.element(automatic).toHaveAttribute('aria-checked', 'true');
	expect(requests).toHaveLength(2);
});

// A failed account check must remove private data, not just cover it with a dialog.
it('conceals the previous activity when the account service cannot confirm who is reading', async () => {
	const { requests } = replies(
		Response.json({ worlds: [north] }),
		Response.json({ actor, world: north.did, entries: [scene] }),
		Response.error(),
		Response.json({ accounts: [session] })
	);

	const guard = await render(AccountGuard, { active: actor });
	await render(Home, { data });
	await automatic.click();
	await expect.element(unread).toBeVisible();
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	await expect.element(guard.getByRole('alert')).toHaveTextContent(/Could not verify/);
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court/);
	await guard.getByRole('button', { name: 'Check again' }).click();
	await expect.element(manual).toBeVisible();
	expect(requests).toHaveLength(4);
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court/);
});

// A suspended view may recover its controls, but that is not a new visit or a request to check again.
it.each([
	'motet:account-check-failed',
	'motet:stale-account',
	'pagehide',
	'motet:changing-account',
	'motet:safety-changed',
	'visibilitychange',
	'storage'
])('clears automatic results on %s and requires an explicit check to resume', async (event) => {
	const { requests } = replies(
		Response.json({ worlds: [north] }),
		Response.json({ actor, world: north.did, entries: [scene] }),
		Response.json({ worlds: [invite] })
	);

	await render(Home, { data });
	await automatic.click();
	await expect.element(unread).toBeVisible();

	if (event === 'storage') {
		localStorage.clear();
		window.dispatchEvent(new StorageEvent('storage'));
	} else if (event === 'visibilitychange') {
		const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
		document.dispatchEvent(new Event(event));
		hidden.mockReturnValue(false);
		document.dispatchEvent(new Event(event));
	} else window.dispatchEvent(new Event(event));

	if (event !== 'storage' && event !== 'motet:safety-changed') {
		expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court/);
		notifyAccounts([session]);
	}

	await expect.element(manual).toBeVisible();
	await expect.element(automatic).toHaveAttribute('aria-checked', String(event !== 'storage'));
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court/);
	expect(requests).toHaveLength(2);
	await manual.click();
	await expect.element(page.getByRole('button', { name: /Spring Court/ })).toBeVisible();
});

// A public page reset remounts the private feed. It is not consent to fetch a new directory.
it('requires a manual private check when a safety change returns the Inbox to page one', async () => {
	const { requests, inbox } = replies(
		Response.json({ worlds: [invite] }),
		Response.json({ worlds: [north] }),
		Response.json({ actor, world: north.did, entries: [scene] })
	);

	inbox.cursor = 'next';
	const screen = await render(Inbox, { did: actor, memberPlayEnabled: true });
	await automatic.click();
	await expect.element(screen.getByRole('button', { name: /Spring Court/ })).toBeVisible();
	await screen.getByRole('button', { name: 'Next', exact: true }).click();
	await expect.element(automatic).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(automatic).toHaveAttribute('aria-checked', 'true');
	await expect.element(manual).toBeVisible();
	expect(requests).toHaveLength(1);
	await manual.click();
	await expect.element(unread).toBeVisible();
});

// A refusal of a public mark also invalidates private results and queued reads in this tab.
it('conceals the Inbox on a refused mark-all and ignores a late private reply after rechecking', async () => {
	const waiting = Promise.withResolvers<Response>();

	const { requests, writes, marks } = replies(
		Response.json({ worlds: [invite, north] }),
		waiting.promise,
		Response.json({ accounts: [session] }),
		Response.json({ worlds: [south] }),
		Response.json({ actor, world: south.did, entries: [turn] })
	);

	marks.push(new Response(null, { status: 401 }));
	const guard = await render(AccountGuard, { active: actor });
	const screen = await render(Inbox, { did: actor, memberPlayEnabled: true });
	await automatic.click();
	await expect.element(screen.getByRole('button', { name: /Spring Court/ })).toBeVisible();
	await screen.getByRole('button', { name: 'Mark all public posts as read' }).click();
	const recheck = guard.getByRole('button', { name: 'Check again' });
	await expect.element(recheck).toBeVisible();
	expect(document.body.textContent).not.toMatch(/Spring Court|Winter Court/);
	await recheck.click();
	await screen.getByRole('button', { name: 'Refresh', exact: true }).click();
	await expect.element(automatic).toHaveAttribute('aria-checked', 'true');
	expect(requests).toHaveLength(3);
	await manual.click();
	await expect.element(screen.getByRole('button', { name: /Summer Court/ })).toBeVisible();
	waiting.resolve(Response.json({ actor, world: north.did, entries: [scene] }));
	await new Promise(requestAnimationFrame);
	expect(document.body.textContent).not.toMatch(/Spring Court|Winter Court|Deep Snow/);
	expect(writes).toHaveLength(1);
});

// An unsuccessful save must not silently enable automatic requests or disable manual access.
it('keeps the option off when storage rejects it, without blocking a manual check', async () => {
	const { requests } = replies(Response.json({ worlds: [invite] }));
	await render(Home, { data });
	vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
		throw new DOMException('Storage denied');
	});
	await automatic.click();
	await expect.element(page.getByText(/Couldn’t confirm your choice/)).toBeVisible();
	await expect.element(automatic).toHaveAttribute('aria-checked', 'false');
	expect(requests).toHaveLength(0);
	await manual.click();
	await expect.element(page.getByRole('button', { name: /Spring Court/ })).toBeVisible();
});

// A storage error can leave the preference enabled. Hide the data anyway and let the player retry.
it('conceals the feed without claiming a failed opt-out was saved', async () => {
	replies(Response.json({ worlds: [invite] }));
	await render(Home, { data });
	await automatic.click();
	await expect.element(page.getByRole('button', { name: /Spring Court/ })).toBeVisible();

	vi.spyOn(Storage.prototype, 'removeItem').mockImplementationOnce(() => {
		throw new DOMException('Storage denied');
	});
	await automatic.click();
	await expect.element(page.getByText(/automatic checks may still be on/)).toBeVisible();
	expect(document.body.textContent).not.toContain(invite.displayName);
	await expect.element(automatic).toHaveAttribute('aria-checked', 'true');
	await automatic.click();
	await expect.element(automatic).toHaveAttribute('aria-checked', 'false');
});

// A stalled public check must not hide an invitation. A blind fan-out could check unjoined or blocked Worlds.
it('checks only visible private memberships on demand and keeps choices out of public navigation', async () => {
	await page.viewport(1240, 850);
	const blockedWorld = member('d', 'Autumn Court');
	const world = { ...member('e', 'Public'), membersOnly: false };
	const cursor = 'after-midnight';

	const { requests, words, blocked } = replies(
		Response.json({ worlds: [north, invite, blockedWorld, world, south] }),
		Response.json({ actor, world: north.did, entries: [scene], cursor }),
		Response.json({ actor, world: south.did, entries: [turn] }),
		Response.json({ actor, world: north.did, entries: [{ ...scene, label: 'Ice melt' }] })
	);

	words.push('deep snow');
	blocked.push(blockedWorld.did);
	const screen = await render(Home, { data });
	const button = screen.getByRole('button', { name: 'Check private activity' });
	await expect.element(button).toBeVisible();
	expect(requests).toHaveLength(0);
	await button.click();
	const panel = screen.getByRole('region', { name: 'Private activity' });
	await expect
		.element(panel.getByRole('button', { name: /View invitation.*Spring/ }))
		.toBeVisible();
	await expect
		.element(panel.getByRole('button', { name: /Unnamed scene.*Your turn/ }))
		.toBeVisible();
	await panel.getByRole('button', { name: 'More scenes' }).click();
	await expect.element(panel.getByRole('button', { name: /Ice melt.*Unread posts/ })).toBeVisible();
	expect(document.body.textContent).not.toMatch(/Deep Snow|Autumn Court/);
	expect(await Promise.all(requests.map((request) => request.json()))).toEqual([
		{},
		{ actor, world: north.did, action: 'list' },
		{ actor, world: south.did, action: 'list' },
		{ actor, world: north.did, action: 'list', cursor }
	]);

	expectPrivate(requests, [
		north.did,
		south.did,
		invite.did,
		cursor,
		turn.choice,
		scene.choice,
		'Ice melt'
	]);
});

// A public read request must not advance a private saved place or reuse a choice on a different World.
it('keeps private unread activity across a public bulk read and drops a mismatched next page', async () => {
	const { writes } = replies(
		Response.json({ worlds: [north] }),
		Response.json({ actor, world: north.did, entries: [scene], cursor: 'next' }),
		Response.json({ actor, world: south.did, entries: [turn] })
	);

	const screen = await render(Inbox, { did: actor, memberPlayEnabled: true });
	await screen.getByRole('button', { name: 'Check private activity' }).click();
	const unread = screen.getByRole('button', { name: /Deep Snow.*Unread posts/ });
	await expect.element(unread).toBeVisible();
	const mark = screen.getByRole('button', { name: 'Mark all public posts as read' });
	await mark.click();
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor, all: true, read: true }]);
	await expect.element(unread).toBeVisible();
	await screen.getByRole('button', { name: 'More scenes' }).click();
	await expect.element(screen.getByText(/Couldn’t confirm access/)).toBeVisible();
	expect(document.body.textContent).not.toMatch(/Deep Snow|Winter Court|Your turn/);
});

// A stale request resolving after hide must neither restore its entries nor start a queued check.
it.each(['motet:changing-account', 'motet:stale-account', 'pagehide', 'motet:safety-changed'])(
	'cancels the whole page, including waiting Worlds, on %s',
	async (event) => {
		const waiting = Promise.withResolvers<Response>();

		const { requests } = replies(
			Response.json({ worlds: [north, south, member('f', 'Night Court')] }),
			waiting.promise,
			waiting.promise
		);

		const screen = await render(Home, { data });
		await screen.getByRole('button', { name: 'Check private activity' }).click();
		await expect.poll(() => requests.length).toBe(3);
		await expect.element(screen.getByRole('button', { name: /Winter Court/ })).toBeVisible();
		window.dispatchEvent(new Event(event));
		waiting.resolve(Response.json({ actor, world: north.did, entries: [scene] }));
		await new Promise(requestAnimationFrame);
		expect(document.body.textContent).not.toMatch(
			/Deep Snow|Winter Court|Night Court|Summer Court/
		);
		expect(requests).toHaveLength(3);
	}
);

// Opening the public menu is not permission to load private Worlds. A hidden tab can return to a different player.
it('opens a private check from the switcher only by request and conceals it synchronously on hide', async () => {
	await page.viewport(320, 640);

	const { requests } = replies(
		Response.json({ worlds: [north, invite] }),
		Response.json({ actor, world: north.did, entries: [scene, turn] })
	);

	const screen = await render(WorldSwitcher, { actor, memberPlayEnabled: true });
	await screen.getByRole('button', { name: 'Switch World' }).click();
	const check = screen.getByRole('menuitem', { name: 'Check private activity' });
	await expect.element(check).toBeVisible();
	expect(requests).toHaveLength(0);
	await check.click();
	const dialog = screen.getByRole('dialog', { name: 'Members-only Worlds' });
	await expect.element(dialog.getByRole('button', { name: /Deep Snow/ })).toBeVisible();
	expect(dialog.element().scrollWidth).toBeLessThanOrEqual(dialog.element().clientWidth);
	vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toMatch(/Deep Snow|Spring Court/);
});

// Loading private scenes is not a request for the entire campaign. Invitations,
// muted announcements and a lost membership must not expose member writing.
it('checks pins only for the chosen membership and drops its activity on denial', async () => {
	const announcement = {
		id: '3jzfcijpj2z2a',
		revision: '3jzfcijpj2z2c',
		author: 'did:web:author.test',
		attendance: [],
		content: {
			kind: 'announcement',
			title: 'Gather at noon',
			body: 'Bring the key.',
			pinned: true,
			links: []
		}
	};

	const muted = {
		...announcement,
		id: '3jzfcijpj2z2b',
		revision: '3jzfcijpj2z2b',
		content: { ...announcement.content, title: 'From the council', body: 'Opening the crypt.' }
	};

	const scope = { actor, world: north.did, membersOnly: true, audience: 'members' };

	const { requests, words } = replies(
		Response.json({ worlds: [north, invite] }),
		Response.json({ actor, world: north.did, entries: [scene] }),
		Response.json({
			...scope,
			archived: false,
			scenes: false,
			lore: false,
			entries: [announcement, muted]
		}),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	words.push('crypt');
	const screen = await render(Home, { data });
	await screen.getByRole('button', { name: 'Check private activity' }).click();
	const check = screen.getByRole('button', { name: 'Check member announcements' });
	await expect.element(check).toBeVisible();
	expect(requests).toHaveLength(2);
	await check.click();
	await expect.element(screen.getByText(announcement.content.body)).toBeVisible();
	await expect.element(screen.getByText(muted.content.title)).not.toBeInTheDocument();
	expect(requests[2].headers.get('X-Motet-Account')).toBe(actor);
	expect(await requests[2].json()).toEqual({ ...scope, action: 'pinned' });
	await screen.getByRole('button', { name: 'Refresh announcements' }).click();
	await expect
		.element(screen.getByRole('button', { name: 'Check private activity' }))
		.toBeVisible();
	expect(document.body.textContent).not.toMatch(/Bring the key|Winter Court|Deep Snow/);
});
