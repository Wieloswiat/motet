import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import GmDesk from './GmDesk.svelte';
import WorldManager from './WorldManager.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const member = 'did:plc:cccccccccccccccccccccccc';
const scope = { world, actor, membersOnly: true };
const player = { member, revision: 'original', suspended: false };
const moderator = { ...scope, owner: false, duties: ['moderation'], archived: false };
const status = { ...scope, owner: false, archived: false, members: [player] };

function requests(...responses: (Response | Promise<Response>)[]) {
	const sent: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/players') return Response.json([]);
		sent.push(new Request(new URL(url, location.origin), init));

		return responses.shift() ?? Response.error();
	});

	return sent;
}

function hide() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));

	return () => {
		hidden.mockRestore();
		document.dispatchEvent(new Event('visibilitychange'));
	};
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A fresh list may include a later reinstatement. Neither the old write response nor a retry
// rebased on that list may suspend the player again.
it('conceals an interrupted suspension, rechecks owner access and retries only the original decision', async () => {
	await page.viewport(390, 844);

	const settings = {
		world,
		revision: 'world',
		public: false,
		membersOnly: true,
		details: { displayName: 'Harbour', joinPolicy: 'invite' }
	};

	const duties = {
		...moderator,
		owner: true,
		duties: ['scenes', 'characters', 'lore', 'moderation'],
		members: [{ member, revision: 'appointment', duties: [] }]
	};

	const list = { ...status, owner: true };
	const latest = { ...list, members: [{ ...player, revision: 'newer' }] };
	const late = Promise.withResolvers<Response>();

	const sent = requests(
		Response.json(settings),
		Response.json(duties),
		Response.json(duties),
		Response.json(list),
		late.promise,
		Response.json(settings),
		Response.json(duties),
		Response.json(latest),
		Response.json(latest)
	);

	const screen = await render(WorldManager, scope);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('GM desk').click();
	await button('World moderation').click();
	await button('Suspend play').click();
	expect(sent).toHaveLength(4);
	await button('Confirm suspension').click();
	const show = hide();
	expect(screen.container.textContent).not.toContain(member);
	expect(sent[4].signal.aborted).toBe(true);
	show();
	late.resolve(Response.json({ ...list, members: [{ ...player, suspended: true }] }));
	await expect.element(screen.getByText('Current status: Not suspended')).toBeVisible();
	expect(sent).toHaveLength(8);
	const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
	await button('Back to GM desk').click();
	expect(confirm).toHaveBeenCalledOnce();
	await button('Retry same change').click();
	await expect.element(button('Suspend play')).toBeVisible();
	expect(screen.container.textContent).not.toContain('Play suspended.');
	const original = await sent[4].json();
	expect(original).toEqual({
		...scope,
		member,
		revision: 'original',
		action: 'suspend',
		op: expect.any(String)
	});
	expect(await sent[8].json()).toEqual(original);

	for (const request of sent) {
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.url).not.toContain(world);
		expect(request.url).not.toContain(member);
	}
});

// An unrelated remaining duty must not recover a moderation target after the tab returns.
it('drops an unconfirmed decision when the co-GM loses moderation duties', async () => {
	const sent = requests(
		Response.json(moderator),
		Response.json(moderator),
		Response.json(status),
		Response.error(),
		Response.json({ ...moderator, duties: ['characters'] })
	);

	const screen = await render(GmDesk, scope);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('World moderation').click();
	await button('Suspend play').click();
	await button('Confirm suspension').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	const show = hide();
	show();
	await expect.element(button('Character review')).toBeVisible();
	await expect.element(button('World moderation')).not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain(member);
	expect(sent).toHaveLength(5);
	const leave = new Event('motet:before-sign-out', { cancelable: true });
	const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
	window.dispatchEvent(leave);
	expect(confirm).not.toHaveBeenCalled();
});

// The World can archive between the duty check and the moderation read. Both changes must then stop.
it('keeps the public World list read-only after archival and forgets it on account switch', async () => {
	await page.viewport(1120, 800);
	const duties = { ...moderator, membersOnly: false };

	const list = {
		...status,
		membersOnly: false,
		archived: true,
		members: [player, { member: 'did:web:another.test', revision: 'next', suspended: true }]
	};

	requests(Response.json(duties), Response.json(duties), Response.json(list));
	const screen = await render(GmDesk, { actor, world });
	await screen.getByRole('button', { name: 'World moderation' }).click();
	await expect.element(screen.getByText(member)).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: /Suspend play|Reinstate play/ }))
		.not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:changing-account'));
	expect(screen.container.textContent).not.toContain(member);
});
