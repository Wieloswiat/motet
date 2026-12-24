import { page as appPage } from '$app/state';
import { tick } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { notifyAccounts } from '#lib/components/accounts.js';
import InboxLink from '#lib/inbox/InboxLink.svelte';
import SceneNotifications from '#lib/inbox/SceneNotifications.svelte';
import WorldNotifications from '#lib/inbox/WorldNotifications.svelte';
import Notifications from '../settings/Notifications.svelte';
import Inbox from './Inbox.svelte';

const did = 'did:plc:reader';
const world = 'did:plc:world';
const scene = 'crossroads';
const id = 'a'.repeat(64);

const item = {
	id,
	world,
	scene,
	kind: 'reply',
	role: 'player',
	author: 'did:plc:player',
	worldName: 'Harbour',
	title: 'Arrival',
	excerpt: 'Shipwreck in the fog.',
	level: 'all',
	following: false,
	epoch: 3,
	seq: 140,
	read: false
};

const settings = {
	actor: did,
	player: 'replies',
	watching: 'mute',
	email: 'off',
	push: false,
	timeZone: 'UTC',
	subscriptions: [
		{
			world,
			scene,
			worldName: 'Harbour',
			title: 'Arrival',
			role: 'player',
			following: true,
			level: 'mute'
		}
	]
};

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

const safety = {
	actor: did,
	revision: '1',
	blocked: [],
	muted: [],
	words: [],
	content: 'warn',
	spoilers: 'warn'
};

function replies(unread: number) {
	return Response.json({
		actor: did,
		counts: { all: unread, needs: unread, player: unread, watching: 0, unread },
		items: unread ? [item] : [],
		cursor: unread > 1 ? id : undefined
	});
}

// A mute can hide a title or a word beyond the excerpt, including the cursor itself.
// A late page must not restore the rows, their counts or a way to mark them read.
it('hides the old Inbox while rechecking a remote mute and drops the stale page', async () => {
	const remote = new BroadcastChannel('motet:safety');
	const later = Promise.withResolvers<Response>();
	const checked = Promise.withResolvers<Response>();
	let muted = false;
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('moderationSafety')) return Response.json(safety);

		if (init.method === 'POST') writes.push(String(init.body));

		if (new Headers(init.headers).get('X-Motet-Account') !== did) return Response.error();

		if (url.includes('cursor=')) return later.promise;

		return muted ? checked.promise : replies(2);
	});

	try {
		const screen = await render(Inbox, { did });
		const link = screen.getByRole('link', { name: /Arrival/ });
		const all = screen.getByRole('button', { name: 'Mark all as read' });
		const filters = screen.getByRole('navigation', { name: 'Inbox filters' });
		await expect.element(link).toHaveTextContent(item.excerpt);
		await expect.element(filters).toHaveTextContent('2');
		await screen.getByRole('button', { name: 'Next' }).click();
		muted = true;
		remote.postMessage('changed');
		await expect.element(link).not.toBeInTheDocument();
		await expect.element(filters).not.toHaveTextContent('2');
		await expect.element(all).toBeDisabled();
		checked.resolve(replies(0));
		await expect.element(screen.getByText('Nothing here.')).toBeVisible();
		later.resolve(replies(1));
		await new Promise(requestAnimationFrame);
		await expect.element(link).not.toBeInTheDocument();
		await expect.element(screen.getByRole('button', { name: 'Previous' })).not.toBeInTheDocument();
		await expect.element(all).toBeDisabled();
		expect(writes).toEqual([]);
	} finally {
		remote.close();
	}
});

// A safety change must neither replay a pending mark-all nor conceal a lost response.
it('keeps an uncertain read mark explicit when safety settings change', async () => {
	const pending = Promise.withResolvers<Response>();
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('moderationSafety')) return Response.json(safety);

		if (init.method !== 'POST') return replies(1);
		writes.push(String(init.body));

		return pending.promise;
	});
	const screen = await render(Inbox, { did });
	await screen.getByRole('button', { name: 'Mark all as read' }).click();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(screen.getByRole('link', { name: /Arrival/ })).not.toBeInTheDocument();
	pending.resolve(Response.error());
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Could not confirm/);
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, all: true, read: true }]);
});

// The badge also appears outside the Inbox. A broadcast after sign-out must not
// reload the old reader's count, even if the request would still succeed.
it('rechecks the badge on a remote safety change but not after account departure', async () => {
	const remote = new BroadcastChannel('motet:safety');
	const checked = Promise.withResolvers<Response>();
	let reads = 0;
	vi.stubGlobal('fetch', async () => (++reads === 2 ? checked.promise : replies(2)));

	try {
		const screen = await render(InboxLink, { did });
		const badge = screen.getByRole('link');
		await expect.element(badge).toHaveAccessibleName('Inbox, 2 unread replies');
		remote.postMessage('changed');
		await expect.element(badge).toHaveAccessibleName('Inbox');
		checked.resolve(replies(1));
		await expect.element(badge).toHaveAccessibleName('Inbox, 1 unread reply');
		window.dispatchEvent(new Event('motet:stale-account'));
		window.dispatchEvent(new Event('motet:safety-changed'));
		await expect.element(badge).toHaveAccessibleName('Inbox');
		expect(reads).toBe(2);
	} finally {
		remote.close();
	}
});

// The layout stays mounted across account switches. Reopening on a saved account
// would show the wrong count; never reopening would miss the feed's fresh reply.
it('accepts fresh Inbox counts after the same reader returns, not while merely saved', async () => {
	vi.spyOn(appPage, 'route', 'get').mockReturnValue({ id: '/inbox' });
	const reader = { did, handle: 'reader.test' };
	const other = { did: 'did:plc:other', handle: 'other.test' };
	let unread = 2;
	vi.stubGlobal('fetch', async (url: string) =>
		url.endsWith('moderationSafety') ? Response.json(safety) : replies(unread)
	);
	const header = await render(InboxLink, { did });
	const badge = header.getByRole('link', { name: /^Inbox/ });
	const feed = await render(Inbox, { did });
	await expect.element(badge).toHaveAccessibleName('Inbox, 2 unread replies');
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(badge).toHaveAccessibleName('Inbox');
	notifyAccounts([other, reader]);
	await tick();
	window.dispatchEvent(
		new CustomEvent('motet:inbox', { detail: { actor: did, counts: { needs: 2 } } })
	);
	await tick();
	await expect.element(badge).toHaveAccessibleName('Inbox');
	unread = 1;
	notifyAccounts([reader]);
	await feed.getByRole('button', { name: 'Refresh' }).click();
	await expect.element(badge).toHaveAccessibleName('Inbox, 1 unread reply');
	window.dispatchEvent(new Event('pagehide'));
	await expect.element(badge).toHaveAccessibleName('Inbox');
});

// A deep link without a place would strand readers on page one. Reading must not close a task.
it('opens the exact page and marks only the selected reply, keeping it under Needs you', async () => {
	await page.viewport(390, 844);
	const writes: string[] = [];

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('moderationSafety')) return Response.json({ ...safety, words: ['shipwreck'] });

		if (new Headers(init.headers).get('X-Motet-Account') !== did || init.cache !== 'no-store')
			return new Response(null, { status: 401 });

		if (init.method === 'POST') {
			writes.push(String(init.body));

			return Response.json({ actor: did, ok: true });
		}

		const unread = writes.length ? 0 : 1;

		return Response.json({
			actor: did,
			counts: { all: unread, needs: unread, player: unread, watching: 0, unread },
			items: [{ ...item, read: !unread }]
		});
	});
	const screen = await render(Inbox, { did });
	const link = screen.getByRole('link', { name: /Arrival/ });
	await expect
		.element(link)
		.toHaveAttribute('href', '/w/did%3Aplc%3Aworld/play/crossroads?from=3:140');
	await expect.element(screen.getByText('Checking safety settings…')).not.toBeInTheDocument();
	await expect.element(link).not.toHaveTextContent('Shipwreck');
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await screen.getByRole('button', { name: /Notifications for Arrival/ }).click();
	await screen.getByRole('button', { name: 'Mark as read', exact: true }).click();
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Mark all as read' })).toBeDisabled();
	await expect.element(screen.getByRole('heading', { name: 'Needs you' })).toBeVisible();
	await expect.element(link).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, id, read: true }]);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(link).not.toBeInTheDocument();
});

// The active cookie can change while a browser tab still belongs to the old reader.
it('rejects another reader’s notifications before revealing titles or controls', async () => {
	vi.stubGlobal('fetch', async () =>
		Response.json({ actor: 'did:plc:other', counts: { all: 1 }, items: [item] })
	);
	const screen = await render(Inbox, { did });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('link', { name: /Arrival/ })).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'Mark all as read' })).toBeDisabled();
});

function captureChanges(unavailable?: number) {
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		if (init.method !== 'POST')
			return Response.json({ ...settings, unavailable: writes.length ? undefined : unavailable });
		writes.push(String(init.body));

		return Response.json({ actor: did, ok: true });
	});

	return writes;
}

// Reset must preserve the follow, other scenes and global defaults; unfollow must not set a mute.
it('keeps following independent of notification levels on both World and scene controls', async () => {
	await page.viewport(1280, 1000);
	const writes = captureChanges();
	const form = await render(WorldNotifications, { did, world });
	await form.getByRole('button', { name: 'Use World setting' }).click();
	await expect.element(form.getByText('Saved.')).toBeVisible();
	await form.unmount();
	const controls = await render(SceneNotifications, { did, world, scene });
	await controls.getByRole('button', { name: 'Notify me' }).click();
	await controls.getByRole('switch', { name: 'Watch this scene' }).click();
	await expect.element(controls.getByText('Saved.')).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, world, scene, level: 'inherit' },
		{ actor: did, world, scene, following: false }
	]);
});

// Unavailable choices use up the quota too. Existing exceptions must still be editable at the limit.
it('offers a way to free space instead of a new watch when all 100 slots are in use', async () => {
	const writes = captureChanges(99);
	const form = await render(WorldNotifications, { did, world });
	await expect
		.element(form.getByRole('link', { name: 'Notification settings' }))
		.toHaveAttribute('href', '/settings#notifications');
	await expect
		.element(form.getByRole('switch', { name: 'Watch this World' }))
		.not.toBeInTheDocument();
	await form.getByRole('button', { name: 'Use World setting' }).click();
	await expect.element(form.getByText('Saved.')).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, world, scene, level: 'inherit' }
	]);
});

// A temporary outage must not cost a watch if the reader cancels, or reset visible watches.
it('confirms clearing only unavailable subscriptions and checks the result', async () => {
	await page.viewport(390, 844);
	const writes = captureChanges(99);
	vi.stubGlobal('confirm', () => false);
	const form = await render(Notifications, { did });
	const clear = form.getByRole('button', { name: 'Clear unavailable' });
	await expect.element(form.getByText(/99 of your 100/)).toBeVisible();
	await clear.click();
	expect(writes).toHaveLength(0);
	vi.stubGlobal('confirm', () => true);
	await clear.click();
	await expect.element(form.getByText('Saved.')).toBeVisible();
	await expect.element(clear).not.toBeInTheDocument();
	await expect.element(form.getByRole('link', { name: 'Arrival' })).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, clearUnavailable: 99 }]);
});

// Updating the digest schedule must not opt in to email or push, even for an overnight range.
it('saves quiet hours only, preserving the selected zone and delivery consent', async () => {
	const writes = captureChanges();
	const form = await render(Notifications, { did });
	await form.getByText('Quiet hours', { exact: true }).click();
	await form.getByLabelText('From').fill('23:30');
	await form.getByLabelText('To', { exact: true }).fill('06:30');
	await form.getByRole('combobox', { name: 'Time zone' }).selectOptions('Europe/Warsaw');
	await form.getByRole('button', { name: 'Save quiet hours' }).click();
	await expect.element(form.getByText('Saved.')).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, quietStart: '23:30', quietEnd: '06:30', timeZone: 'Europe/Warsaw' }
	]);
});
