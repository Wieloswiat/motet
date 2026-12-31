import { tick } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import '../../app.css';
import Home from '../../routes/+page.svelte';

const actor = 'did:plc:reader';
const session = { did: actor, handle: 'reader.example.net' };
const other = { did: 'did:plc:other', handle: 'other.example.net' };

const data = {
	session,
	memberPlayEnabled: false,
	offerSignup: false,
	yours: { worlds: [] },
	discover: { worlds: [] }
};

const turn = {
	kind: 'turn',
	world: 'did:plc:north',
	worldName: 'Harbour',
	scene: 'eve:3',
	sceneCid: 'bafyreigmevztmbi5iapm3xwsh4tfph7k5ld7mxgstvbpfx6nrql5xwhama',
	title: 'Café at dusk',
	dueAt: '2027-01-03T08:00:00Z'
};

const invite = { kind: 'invited', world: 'did:plc:south', worldName: 'Harbour' };
const revision = { kind: 'revise', world: 'did:plc:west', updatedAt: '2027-01-01T10:00:00Z' };

function replies(...pages: (Response | Promise<Response>)[]) {
	const reads: Request[] = [];
	const words: string[] = [];
	const blocked: string[] = [];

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

		if (url.includes('.inbox?')) return Response.json({ actor, items: [], counts: { needs: 0 } });
		reads.push(new Request(new URL(url, location.origin), init));

		return pages.shift() ?? Response.error();
	});

	return { reads, words, blocked };
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// A filtered page can be empty, and Worlds with the same name must not send players to each other.
it('finds a turn on page two and pins each destination without putting activity in a URL', async () => {
	const cursor = 'opaque-continuation';

	const { reads } = replies(
		Response.json({ actor, items: [], cursor }),
		Response.json({ actor, items: [turn, invite, revision], cursor: 'more' })
	);

	const screen = await render(Home, { data });
	const activity = screen.getByRole('region', { name: 'Player activity' });
	const link = activity.getByRole('link', { name: /Your turn/ });
	await expect.element(link).toHaveAttribute('href', '/w/did%3Aplc%3Anorth/play/eve%3A3');
	await expect.element(link).toHaveTextContent(/Due /);
	await expect
		.element(activity.getByRole('link', { name: /Invitation/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Asouth/members');
	await expect
		.element(activity.getByRole('link', { name: /Changes requested/ }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Awest/apply');
	expect(await Promise.all(reads.map((request) => request.json()))).toEqual([{}, { cursor }]);

	for (const request of reads) {
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.listActivity`);
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.cache).toBe('no-store');
	}
});

// Sparse Worlds must not cause an unbounded walk or skip the first unseen cursor on More.
it('stops after three empty pages, resumes on demand and returns to the start', async () => {
	const { reads, blocked } = replies(
		Response.json({ actor, items: [], cursor: 'second' }),
		Response.json({ actor, items: [invite], cursor: 'third' }),
		Response.json({ actor, items: [], cursor: 'fourth' }),
		Response.json({ actor, items: [turn] }),
		Response.json({ actor, items: [revision] })
	);

	blocked.push(invite.world);
	const screen = await render(Home, { data });
	const activity = screen.getByRole('region', { name: 'Player activity' });
	await expect.element(activity.getByText('No activity on this page.')).toBeVisible();
	expect(reads).toHaveLength(3);
	await activity.getByRole('button', { name: 'More activity' }).click();
	await expect.element(activity.getByRole('link', { name: /Your turn/ })).toBeVisible();
	await activity.getByRole('button', { name: 'First page' }).click();
	await expect.element(activity.getByRole('link', { name: /Changes requested/ })).toBeVisible();
	expect(await Promise.all(reads.map((request) => request.json()))).toEqual([
		{},
		{ cursor: 'second' },
		{ cursor: 'third' },
		{ cursor: 'fourth' },
		{}
	]);
});

// A late continuation can otherwise replace the checked page, including its muted or blocked rows.
it('resets paging on a safety change and suppresses both muted titles and blocked Worlds', async () => {
	const old = Promise.withResolvers<Response>();

	const { reads, words, blocked } = replies(
		Response.json({ actor, items: [turn], cursor: 'next' }),
		Response.json({ actor, items: [], cursor: 'auto' }),
		old.promise,
		Response.json({ actor, items: [turn, invite, revision] })
	);

	const screen = await render(Home, { data });
	await screen.getByRole('button', { name: 'More activity' }).click();
	await expect.poll(() => reads.length).toBe(3);
	words.push('CAFE\u0301');
	blocked.push(invite.world);
	window.dispatchEvent(new Event('motet:safety-changed'));
	const changed = screen.getByRole('link', { name: /Changes requested/ });
	await expect.element(changed).toBeVisible();
	old.resolve(Response.json({ actor, items: [{ ...turn, title: 'Late page' }] }));
	await new Promise(requestAnimationFrame);
	await expect.element(changed).toBeVisible();
	expect(document.body.textContent).not.toMatch(/Café|Late page|Harbour/);
	expect(await reads[3].json()).toEqual({});
});

// A saved account is not the active account. Back must not restore a previous turn or a stale invitation.
it('clears activity on hide and reloads only for the verified player, including after Back', async () => {
	const { reads } = replies(
		Response.json({ actor, items: [turn] }),
		Response.json({ actor, items: [invite] }),
		Response.json({ actor, items: [revision] })
	);

	const screen = await render(Home, { data });
	await expect.element(screen.getByRole('link', { name: /Your turn/ })).toBeVisible();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(turn.title);
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	notifyAccounts([other, session]);
	await tick();
	expect(reads).toHaveLength(1);
	notifyAccounts([session]);
	await expect.element(screen.getByRole('link', { name: /Invitation/ })).toBeVisible();
	window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }));
	expect(document.body.textContent).not.toContain(invite.worldName);
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	notifyAccounts([session]);
	await expect.element(screen.getByRole('link', { name: /Changes requested/ })).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	expect(document.body.textContent).not.toContain('Changes requested');
});

// A stale response is not evidence that the viewer can see another player's invitation or needs to renew.
it('rejects a mismatched account and never starts renewal while loading Home', async () => {
	const { reads } = replies(
		Response.json({ actor: other.did, items: [invite] }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await render(Home, { data });
	const retry = screen.getByRole('button', { name: 'Retry activity' });
	await expect.element(retry).toBeVisible();
	expect(document.body.textContent).not.toContain(invite.worldName);
	await retry.click();
	await screen.getByText('Show turns, invitations and applications').click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	expect(reads).toHaveLength(2);
});
