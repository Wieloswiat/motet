import { page as appPage } from '$app/state';
import { tick } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { notifyAccounts } from '#lib/components/accounts.js';
import InboxLink from '#lib/inbox/InboxLink.svelte';
import SceneNotifications from '#lib/inbox/SceneNotifications.svelte';
import WorldNotifications from '#lib/inbox/WorldNotifications.svelte';
import Home from '../+page.svelte';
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

function inboxResponses(
	feed: (url: string, init: RequestInit) => Response | Promise<Response>,
	{
		words = [],
		activity = () => Response.json({ actor: did, items: [] })
	}: { words?: string[]; activity?: (init: RequestInit) => Response } = {}
) {
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('moderationSafety')) return Response.json({ ...safety, words });

		if (url.endsWith('.listActivity')) return activity(init);

		return feed(url, init);
	});
}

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
	inboxResponses((url, init) => {
		if (init.method === 'POST') writes.push(String(init.body));

		if (new Headers(init.headers).get('X-Motet-Account') !== did) return Response.error();

		if (url.includes('cursor=')) return later.promise;

		return muted ? checked.promise : replies(2);
	});

	try {
		const screen = await render(Inbox, { did });
		const link = screen.getByRole('link', { name: /Arrival/ });
		const all = screen.getByRole('button', { name: 'Mark all posts as read' });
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
		await expect.element(screen.getByText('No public posts.')).toBeVisible();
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
	inboxResponses((_url, init) => {
		if (init.method !== 'POST') return replies(1);
		writes.push(String(init.body));

		return pending.promise;
	});
	const screen = await render(Inbox, { did });
	await screen.getByRole('button', { name: 'Mark all posts as read' }).click();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(screen.getByRole('link', { name: /Arrival/ })).not.toBeInTheDocument();
	pending.resolve(Response.error());
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Could not confirm/);
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, all: true, read: true }]);
});

// Invitations are current state, not unread posts. Mixing the feeds would count an
// invitation twice on page two, or let a bulk read hide it from Needs you.
it('keeps player activity on page one and out of public post read marks', async () => {
	const writes: string[] = [];
	inboxResponses(
		(url, init) => {
			if (init.method === 'POST') {
				writes.push(String(init.body));

				return Response.json({ actor: did, ok: true });
			}

			return replies(writes.length ? 0 : url.includes('cursor=') ? 1 : 2);
		},
		{
			activity: () =>
				Response.json({
					actor: did,
					items: [
						{ kind: 'invited', world, worldName: 'Harbour' },
						{
							kind: 'pending',
							world: 'did:plc:hill',
							worldName: 'Hilltop',
							updatedAt: '2026-12-01T12:30:00Z'
						}
					]
				})
		}
	);
	const screen = await render(Inbox, { did });
	const invite = screen.getByRole('link', { name: /Invitation.*Harbour/ });
	const pending = screen.getByRole('link', { name: /Hilltop/ });
	const all = screen.getByRole('button', { name: 'Mark all posts as read' });
	await expect.element(invite).toBeVisible();
	await expect.element(pending).toBeVisible();
	await screen.getByRole('button', { name: 'Next' }).click();
	await expect.element(invite).not.toBeInTheDocument();
	await screen.getByRole('button', { name: /Needs you/ }).click();
	await expect.element(invite).toBeVisible();
	await expect.element(pending).not.toBeInTheDocument();
	await all.click();
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	await expect.element(all).toBeDisabled();
	await expect.element(invite).toBeVisible();
	await screen.getByRole('button', { name: 'Unread' }).click();
	await expect.element(invite).not.toBeInTheDocument();
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, all: true, read: true }]);
});

// Refreshing just the posts would leave a cancelled invitation on screen. A read mark
// must not have the opposite effect and silently jump back to the first invitation.
it('rechecks player activity from the start on reselect and Refresh, not mark-all', async () => {
	let unavailable = false;
	let first = 'Harbour';
	inboxResponses(
		(_url, init) => {
			if (init.method === 'POST') return Response.json({ actor: did, ok: true });

			return unavailable ? Response.error() : replies(1);
		},
		{
			activity: (init) => {
				const { cursor }: { cursor?: string } = JSON.parse(String(init.body));
				const worldName = cursor ? 'Island' : first;

				return Response.json({
					actor: did,
					items: [{ kind: 'invited', world, worldName }],
					cursor: cursor ? undefined : 'next'
				});
			}
		}
	);
	const screen = await render(Inbox, { did });
	const invitation = screen.getByRole('link', { name: /Invitation/ });
	await expect.element(invitation).toHaveTextContent('Harbour');
	await screen.getByRole('button', { name: 'More activity' }).click();
	await expect.element(invitation).toHaveTextContent('Island');
	await screen.getByRole('button', { name: 'Mark all posts as read' }).click();
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	await expect.element(invitation).toHaveTextContent('Island');
	unavailable = true;
	first = 'Highlands';
	await screen
		.getByRole('navigation', { name: 'Inbox filters' })
		.getByRole('button', { name: /All/ })
		.click();
	await expect.element(invitation).toHaveTextContent('Highlands');
	unavailable = false;
	first = 'Mainland';
	await screen.getByRole('button', { name: 'Refresh' }).click();
	await expect.element(invitation).toHaveTextContent('Mainland');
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
		await expect.element(badge).toHaveAccessibleName('Inbox, 2 unread replies and mentions');
		remote.postMessage('changed');
		await expect.element(badge).toHaveAccessibleName('Inbox');
		checked.resolve(replies(1));
		await expect.element(badge).toHaveAccessibleName('Inbox, 1 unread reply or mention');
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
	inboxResponses(() => replies(unread));
	const header = await render(InboxLink, { did });
	const badge = header.getByRole('link', { name: /^Inbox/ });
	const feed = await render(Inbox, { did });
	await expect.element(badge).toHaveAccessibleName('Inbox, 2 unread replies and mentions');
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
	await expect.element(badge).toHaveAccessibleName('Inbox, 1 unread reply or mention');
	window.dispatchEvent(new Event('pagehide'));
	await expect.element(badge).toHaveAccessibleName('Inbox');
});

// An aborted save can finish after the account guard has verified a fresh visit.
it('hides posts on a failed account check and ignores a late refusal after explicit refresh', async () => {
	const mark = Promise.withResolvers<Response>();
	let saves = 0;
	inboxResponses((_url, init) => {
		if (init.method !== 'POST') return replies(1);
		saves++;

		return mark.promise;
	});
	const screen = await render(Inbox, { did });
	const link = screen.getByRole('link', { name: /Arrival/ });
	await expect.element(link).toBeVisible();
	await screen.getByRole('button', { name: 'Mark all posts as read' }).click();
	window.dispatchEvent(new Event('motet:account-check-failed'));
	expect(document.body.textContent).not.toContain(item.excerpt);
	notifyAccounts([{ did, handle: 'reader.test' }]);
	await screen.getByRole('button', { name: 'Refresh' }).click();
	await expect.element(link).toBeVisible();
	mark.resolve(new Response(null, { status: 401 }));
	await new Promise(requestAnimationFrame);
	await expect.element(link).toBeVisible();
	expect(saves).toBe(1);
});

// A deep link without a place would strand readers on page one. Reading must not close a task.
it('opens the exact page and marks only the selected reply, keeping it under Needs you', async () => {
	await page.viewport(390, 844);
	const writes: string[] = [];

	inboxResponses(
		(_url, init) => {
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
		},
		{ words: ['shipwreck'] }
	);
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
	await screen.getByRole('menuitem', { name: 'Mark as read', exact: true }).click();
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Mark all posts as read' }))
		.toBeDisabled();
	await expect.element(screen.getByRole('heading', { name: 'Needs you' })).toBeVisible();
	await expect.element(link).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([{ actor: did, id, read: true }]);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(link).not.toBeInTheDocument();
});

// A matching World default is not an explicit scene choice. Escape must not save,
// and choosing All posts must pin the level without following or reading the scene.
it('lets keyboard users override an inherited level without changing the watch or read mark', async () => {
	const writes: string[] = [];
	inboxResponses((_url, init) => {
		if (init.method !== 'POST') return replies(1);
		writes.push(String(init.body));

		return Response.json({ actor: did, ok: true });
	});
	const screen = await render(Inbox, { did });
	const trigger = screen.getByRole('button', { name: 'Notifications for Arrival: All posts' });
	await trigger.click();
	const menu = screen.getByRole('menu');
	await expect.element(menu).toHaveFocus();
	await expect
		.element(menu.getByRole('menuitemradio', { name: /Use World setting/ }))
		.toHaveAttribute('aria-checked', 'true');
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
	expect(writes).toHaveLength(0);
	await userEvent.keyboard('{Enter}');
	await expect.element(menu).toHaveFocus();
	await userEvent.keyboard('{Home}');
	const all = menu.getByRole('menuitemradio', { name: 'All posts', exact: true });
	await expect.element(menu).toHaveAttribute('aria-activedescendant', all.element().id);
	await userEvent.keyboard('{Enter}');
	await expect.element(screen.getByText('Saved.')).toBeVisible();
	await expect.element(trigger).toHaveFocus();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, world, scene, level: 'all' }
	]);
});

// The active cookie can change while a browser tab still belongs to the old reader.
it('rejects another reader’s notifications before revealing titles or controls', async () => {
	inboxResponses(() =>
		Response.json({ actor: 'did:plc:other', counts: { all: 1 }, items: [item] })
	);
	const screen = await render(Inbox, { did });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('link', { name: /Arrival/ })).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Mark all posts as read' }))
		.toBeDisabled();
});

function captureChanges(unavailable?: number) {
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/inbox-email' && init.body === JSON.stringify({ action: 'status' }))
			return Response.json({ actor: did, state: 'unavailable' });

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

// A legacy server may silently ignore a new preference. It must not appear enabled,
// and retrying after a fresh read must never opt into mail or change watches.
it('requires readback of public mention consent and changes only that choice', async () => {
	const writes: string[] = [];
	let mentions: boolean | undefined;

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/inbox-email') return Response.json({ actor: did, state: 'unavailable' });

		if (new Headers(init.headers).get('X-Motet-Account') !== did) return Response.error();

		if (init.method !== 'POST') return Response.json({ ...settings, mentions });
		writes.push(String(init.body));

		return Response.json({ actor: did, ok: true });
	});

	const screen = await render(Notifications, { did });
	const toggle = screen.getByRole('switch', { name: 'Highlight public mentions' });
	await toggle.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Could not confirm/);
	mentions = true;
	await screen.getByRole('button', { name: 'Refresh' }).click();
	await expect.element(toggle).toBeChecked();
	mentions = false;
	await toggle.click();
	await expect.element(toggle).not.toBeChecked();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, mentions: true },
		{ actor: did, mentions: false }
	]);
});

const mention = { ...item, id: 'b'.repeat(64), kind: 'mention', title: 'After dark', seq: 173 };

// Treating a mention as an ordinary post hides it from Needs you. Reusing the
// reply ID to mark it read would also dismiss the wrong place.
it('links and marks a mention independently of a reply in the same scene', async () => {
	const writes: string[] = [];

	inboxResponses((_url, init) => {
		if (init.method === 'POST') {
			writes.push(String(init.body));

			return Response.json({ actor: did, ok: true });
		}

		const unread = writes.length ? 1 : 2;

		return Response.json({
			actor: did,
			counts: { all: unread, needs: unread, player: unread, watching: 0, unread },
			items: [item, { ...mention, read: !!writes.length }]
		});
	});

	const screen = await render(Inbox, { did });
	const needs = screen.getByRole('button', { name: /Needs you/ });
	await expect.element(needs).toHaveTextContent('2');
	await needs.click();
	const link = screen.getByRole('link', { name: /Mentioned you.*After dark/ });
	await expect
		.element(link)
		.toHaveAttribute('href', '/w/did%3Aplc%3Aworld/play/crossroads?from=3:173');
	await screen.getByRole('button', { name: /Notifications for After dark/ }).click();
	await screen.getByRole('menuitem', { name: 'Mark as read', exact: true }).click();
	await expect.element(needs).toHaveTextContent('1');
	await expect.element(link).not.toHaveTextContent('Unread:');
	await expect
		.element(screen.getByRole('link', { name: /Reply to you/ }))
		.toHaveTextContent('Unread:');
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ actor: did, id: mention.id, read: true }
	]);
});

// Home must not count just the preview, or reload a hidden tab for a saved
// account. A fresh check after a mute must clear the item and its badge together.
it('shows unread mentions on Home only for the verified active player', async () => {
	vi.spyOn(appPage, 'route', 'get').mockReturnValue({ id: '/' });
	const session = { did, handle: 'reader.test' };
	const other = { did: 'did:plc:other', handle: 'other.test' };
	const late = Promise.withResolvers<Response>();
	let reads = 0;

	inboxResponses((url, init) => {
		if (url.endsWith('.inboxSettings')) return Response.json(settings);

		if (
			!url.includes('.inbox?') ||
			!url.includes('filter=needsUnread') ||
			init.cache !== 'no-store' ||
			new Headers(init.headers).get('X-Motet-Account') !== did
		)
			return Response.error();
		reads++;

		if (reads === 2) return late.promise;

		if (reads === 3)
			return Response.json({
				actor: did,
				counts: { all: 2, needs: 1, player: 2, watching: 0, unread: 2 },
				items: [{ ...item, kind: 'post' }]
			});

		if (reads > 3) return replies(0);

		return Response.json({
			actor: did,
			counts: { all: 9, needs: 4, player: 9, watching: 0, unread: 9 },
			items: [mention],
			cursor: id
		});
	});

	const chrome = await render(InboxLink, { did });
	const badge = chrome.getByRole('link', { name: /^Inbox/ });

	const screen = await render(Home, {
		data: {
			session,
			memberPlayEnabled: false,
			offerSignup: false,
			yours: { worlds: [] },
			discover: { worlds: [] }
		}
	});

	const panel = screen.getByRole('region', { name: 'Needs you' });
	const link = panel.getByRole('link', { name: /Mentioned you/ });
	await expect
		.element(link)
		.toHaveAttribute('href', '/w/did%3Aplc%3Aworld/play/crossroads?from=3:173');
	await expect.element(panel).toHaveTextContent('4 unread');
	await expect.element(badge).toHaveAccessibleName('Inbox, 4 unread replies and mentions');
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(mention.title);
	await expect.element(badge).toHaveAccessibleName('Inbox');
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	notifyAccounts([other, session]);
	await tick();
	expect(reads).toBe(1);
	notifyAccounts([session]);
	await vi.waitFor(() => expect(reads).toBe(2));
	window.dispatchEvent(new Event('motet:safety-changed'));
	await vi.waitFor(() => expect(reads).toBe(3));
	const recheck = panel.getByRole('button', { name: 'Recheck' });
	await expect.element(recheck).toBeVisible();
	late.resolve(replies(1));
	await new Promise(requestAnimationFrame);
	await expect.element(panel).not.toHaveTextContent(item.title);
	await expect.element(badge).toHaveAccessibleName('Inbox');
	await recheck.click();
	await expect.element(panel).not.toBeInTheDocument();
	await expect.element(badge).toHaveAccessibleName('Inbox');
});
