import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { notifyAccounts } from '#lib/components/accounts.js';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import Manage from '../../routes/w/[world]/manage/+page.svelte';
import GmDesk from './GmDesk.svelte';
import WorldManager from './WorldManager.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const member = 'did:plc:cccccccccccccccccccccccc';
const scope = { world, actor, membersOnly: true };

const manager = {
	world,
	revision: 'world',
	public: false,
	membersOnly: true,
	details: { displayName: 'Harbour', joinPolicy: 'invite' }
};

const owner = {
	...scope,
	owner: true,
	archived: false,
	duties: ['scenes', 'characters', 'lore', 'moderation'],
	members: [{ member, revision: 'first', duties: [] }]
};

function requests(...responses: (Response | Promise<Response>)[]) {
	const sent: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/players') return Response.json([]);
		sent.push(new Request(new URL(url, location.origin), init));

		return responses.shift() ?? Response.error();
	});

	return sent;
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A fresh roster can reflect a newer appointment, not the one a paused write tried to replace.
it('conceals a private appointment and retries the original grant only after fresh owner checks', async () => {
	await page.viewport(390, 844);
	const newer = { ...owner, members: [{ member, revision: 'next', duties: ['characters'] }] };
	const late = Promise.withResolvers<Response>();

	const sent = requests(
		Response.json(manager),
		Response.json(owner),
		Response.json(owner),
		late.promise,
		Response.json(manager),
		Response.json(newer),
		Response.json(newer)
	);

	const screen = await render(WorldManager, scope);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('GM desk').click();
	await button('Manage co-GMs').click();
	await screen.getByRole('combobox', { name: 'Choose a member' }).selectOptions(member);
	await screen.getByRole('checkbox', { name: /Lore/ }).click();
	await screen.getByRole('checkbox', { name: /Scenes/ }).click();
	await button('Review changes').click();
	// The owner must see who gains access to earlier writing before granting these duties.
	await expect.element(screen.getByText(/existing and future GM notes.*journals/)).toBeVisible();
	await expect.element(screen.getByText(/schedule sessions.*member announcements/)).toBeVisible();
	expect(sent).toHaveLength(3);
	await button('Confirm duties').click();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent).not.toContain(member);
	expect(sent[3].signal.aborted).toBe(true);
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	late.resolve(Response.json(owner));
	await expect.element(button('Retry same change')).toBeVisible();
	await expect.element(screen.getByText('Current duties: Characters')).toBeVisible();
	expect(sent).toHaveLength(6);
	await button('Retry same change').click();
	await expect.element(screen.getByText('Characters', { exact: true })).toBeVisible();
	expect(screen.container.textContent).not.toContain('GM duties saved.');
	const original = await sent[3].json();
	expect(original).toMatchObject({
		...scope,
		member,
		action: 'set',
		revision: 'first',
		op: expect.any(String),
		duties: ['scenes', 'lore']
	});
	expect(await sent[6].json()).toEqual(original);

	for (const request of sent) {
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.url).not.toContain(world);
	}
});

// Archiving cannot prevent revocation, nor allow adding or replacing duties.
it('lets an owner revoke without removing the player or appointing anyone while archived', async () => {
	await page.viewport(1120, 800);

	const archived = {
		...owner,
		archived: true,
		members: [{ member, revision: 'current', duties: ['scenes'] }]
	};

	const sent = requests(
		Response.json(archived),
		Response.json(archived),
		Response.json({ ...owner, archived: true })
	);

	const screen = await render(GmDesk, { ...scope, owner: true });
	await screen.getByRole('button', { name: 'Manage co-GMs' }).click();
	await screen.getByRole('button', { name: 'Revoke', exact: true }).click();
	expect(screen.getByRole('checkbox').elements()).toHaveLength(0);
	await screen.getByRole('button', { name: 'Confirm revocation' }).click();
	await expect.element(screen.getByText('GM duties revoked.')).toBeVisible();
	expect(await sent[2].json()).toMatchObject({
		action: 'set',
		member,
		revision: 'current',
		duties: []
	});
});

// An old character-review grant cannot survive revocation or a switch while the desk refreshes.
it('shows only assigned actions and never restores them from a late reply', async () => {
	const reviewer = { ...scope, owner: false, archived: false, duties: ['characters'] };
	const late = Promise.withResolvers<Response>();

	const sent = requests(
		Response.json(reviewer),
		Response.json({ ...reviewer, duties: ['lore'] }),
		late.promise
	);

	const screen = await render(GmDesk, { ...scope, openLore: vi.fn() });
	const button = (name: string) => screen.getByRole('button', { name });
	await expect.element(button('Character review')).toBeVisible();
	await expect.element(button('Manage co-GMs')).not.toBeInTheDocument();
	await button('Character review').click();
	await expect.element(button('Open Lore')).toBeVisible();
	await expect.element(button('Review characters')).not.toBeInTheDocument();
	expect(screen.getByRole('link').elements()).toHaveLength(0);
	window.dispatchEvent(new Event('motet:changing-account'));
	await expect.element(button('Open Lore')).not.toBeInTheDocument();
	// If the account switch failed, matching the old account still requires fresh duties.
	notifyAccounts([{ did: actor, handle: 'player.test' }]);
	await expect.element(button('Open Lore')).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:leaving-account'));
	late.resolve(Response.json(reviewer));
	await expect.element(button('Character review')).not.toBeInTheDocument();
	expect(sent[2].signal.aborted).toBe(true);
});

// A second route must not be needed to run a scene, nor can the shortcut bypass a mute.
it('routes a non-owner to only their open, visible scenes without fetching applications', async () => {
	await page.viewport(1120, 800);

	const scene = (title: string, state: string) => ({
		uri: `at://${world}/at.motet.pilot.scene/${title}`,
		value: { $type: 'at.motet.pilot.scene', title, state, cast: [actor], openedBy: actor }
	});

	const listing = {
		scenes: [scene('Tower', 'open'), scene('Garden', 'closed'), scene('Keep', 'open')]
	};

	const duty = {
		world,
		actor,
		owner: false,
		membersOnly: false,
		archived: false,
		duties: ['scenes']
	};

	const filters = {
		revision: 'filter',
		words: ['tower'],
		blocked: [],
		muted: [],
		content: 'warn',
		spoilers: 'hide'
	};

	const fetcher = vi.fn(async (url: string) => {
		if (url.endsWith('manageWorld')) return Response.json({ error: 'Forbidden' }, { status: 403 });

		if (url.endsWith('gmRoles')) return Response.json(duty);

		if (url.includes('listScenes?')) return Response.json(listing);

		if (url.endsWith('moderationSafety')) return Response.json(filters);

		return Response.error();
	});

	vi.stubGlobal('fetch', fetcher);
	const path = `/w/${encodeURIComponent(world)}`;

	const screen = await render(Manage, {
		params: { world },
		form: null,
		data: {
			world: { did: world },
			session: { did: actor, handle: 'player.test' },
			returnTo: `${path}/manage`,
			reader: DEFAULT_PREFERENCES,
			worldReaders: [],
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: false
		}
	});

	await expect
		.element(screen.getByRole('link', { name: 'Keep open' }))
		.toHaveAttribute('href', `${path}/play/Keep`);
	await expect
		.element(screen.getByRole('button', { name: 'Delete World' }))
		.not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain('Garden');
	expect(screen.container.textContent).not.toContain('Tower');
	expect(fetcher.mock.calls.some(([url]) => url.endsWith('applications'))).toBe(false);
});
