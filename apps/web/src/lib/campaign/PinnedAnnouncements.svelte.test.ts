import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import MemberOverview from '#lib/member-play/MemberOverview.svelte';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { replies } from '../../../test/member-requests.js';
import Overview from '../../routes/w/[world]/+page.svelte';
import '../../app.css';
import PinnedAnnouncements from './PinnedAnnouncements.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const player = { did: actor, handle: 'reader.example.net' };
const scope = { actor, world, membersOnly: true };
const request = { ...scope, audience: 'members', action: 'pinned' };

const pin = {
	id: '3jzfcijpj2z2a',
	revision: '3jzfcijpj2z2c',
	author: other,
	attendance: [],
	content: {
		kind: 'announcement',
		title: 'Gather at the wharf',
		body: '![Key](https://example.net/private.png) [Chart](/map) <img src="/missing">',
		links: [],
		pinned: true
	}
};

const book = {
	...scope,
	audience: 'members',
	archived: true,
	scenes: false,
	lore: false,
	entries: [pin]
};

const check = page.getByRole('button', { name: 'Check member announcements' });
const refresh = page.getByRole('button', { name: 'Refresh announcements' });
const panel = page.getByRole('region', { name: 'Pinned announcements' });

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	localStorage.removeItem('motet.recentWorlds.v1');
});

// A public projection must never warm a member read, store the response
// with recent Worlds, or turn the author's text into a network request.
it('separates public and member announcements even when the active player changes in place', async () => {
	await page.viewport(375, 780);

	const data = {
		world: {
			did: world,
			displayName: 'Harbour',
			config: { announcement: { title: 'Market', body: 'Open daily.' } }
		},
		reader: DEFAULT_PREFERENCES,
		worldReaders: [],
		canManageInvites: false,
		playerDomain: null,
		memberPlayEnabled: false,
		invalidScenes: false,
		hasMoreScenes: false,
		scenesUnavailable: false,
		scenes: [],
		played: null,
		session: null
	};

	const calls = replies(Response.json({ ...book, membersOnly: false }));
	const screen = await render(Overview, { data, params: { world }, form: null });
	await expect.element(screen.getByText('Open daily.')).toBeVisible();
	await expect.element(check).not.toBeInTheDocument();
	await screen.rerender({ data: { ...data, session: player } });
	await expect.element(check).toBeVisible();
	expect(calls).toHaveLength(0);
	await check.click();
	await expect.element(panel.getByText(pin.content.body)).toBeVisible();
	expect(panel.element().querySelector('a, img')).toBeNull();
	expect(calls).toEqual([{ ...request, membersOnly: false }]);
	const stored = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of [pin.id, pin.content.title, 'private.png'])
		expect(stored).not.toContain(value);
	await screen.rerender({ data: { ...data, session: { ...player, did: other } } });
	await expect.element(panel).not.toBeInTheDocument();
	await expect.element(screen.getByText('Open daily.')).toBeVisible();
	expect(calls).toHaveLength(1);
});

// Restoring the tab checks the account, not membership. Neither a matching
// account nor an archived table is evidence the reader still belongs to it.
it('requires a new member check after hiding the overview and reports revoked access', async () => {
	const calls = replies(
		Response.json(book),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const onDenied = vi.fn();
	await render(MemberOverview, {
		actor,
		world,
		details: { displayName: 'Harbour', joinPolicy: 'invite' },
		archived: true,
		owner: false,
		onplay: vi.fn(),
		onDenied
	});
	await check.click();
	await expect.element(panel).toBeVisible();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(pin.content.title);
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	notifyAccounts([player]);
	await expect.element(check).toBeVisible();
	expect(calls).toEqual([request]);
	await check.click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	expect(onDenied).toHaveBeenCalledOnce();
	await expect.element(panel).not.toBeInTheDocument();
});

// A refresh must close the old panel immediately. An aborted reply can
// still arrive if the transport had already received it during a switch.
it('discards late announcements after an account switch', async () => {
	const late = Promise.withResolvers<Response>();
	let first = true;
	vi.stubGlobal('fetch', () => {
		if (!first) return late.promise;
		first = false;

		return Response.json(book);
	});
	await render(PinnedAnnouncements, scope);
	await check.click();
	await refresh.click();
	await expect.element(panel).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:changing-account'));
	late.resolve(Response.json(book));
	notifyAccounts([player]);
	await expect.element(check).toBeVisible();
	await expect.element(panel).not.toBeInTheDocument();
});

// Never follow a cursor to the full book, or render an unrelated entry
// from a mixed response, even if the first pin is valid.
it.each([
	{ world: other },
	{ cursor: pin.id },
	{ entries: [{ ...pin, content: { ...pin.content, pinned: false } }] },
	{ entries: [pin, { ...pin, id: '3jzfcijpj2z2b', revision: '3jzfcijpj2z2d' }] },
	{ entries: [{ ...pin, content: { ...pin.content, kind: 'note' } }] }
])('rejects invalid pin pages without expanding the read: %#', async (invalid) => {
	const calls = replies(Response.json({ ...book, ...invalid }));
	await render(PinnedAnnouncements, scope);
	await check.click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	await expect.element(panel).not.toBeInTheDocument();
	expect(calls).toEqual([request]);
});
