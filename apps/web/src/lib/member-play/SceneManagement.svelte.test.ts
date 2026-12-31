import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import SceneManagement from './SceneManagement.svelte';
import type { Request as Edit } from './scene-management/edit.js';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const player = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const guest = 'did:plc:cccccccccccccccccccccccc';
const world = 'did:plc:wwwwwwwwwwwwwwwwwwwwwwww';
const id = crypto.randomUUID();
const retained = { id: '3lkpm73o53k42', author: actor, name: 'Birch' };
const removed = { id: '3lkpm73o53k43', author: player, name: 'Maple' };
const added = { id: '3lkpm73o53k44', author: guest, name: 'Hazel', revision: '3lkpm73o53k45' };

const scene = {
	actor,
	id,
	world,
	opener: actor,
	cast: [actor, player],
	memberRoles: [retained, removed],
	closed: false,
	archived: false,
	turnDays: 7,
	sceneCid: 'bafyreiglv5cw6xnmdk4m7gjp2fwg7t4spc6qfzy3tss7r6s6cmqj2zvy3u'
};

const next = { ...scene, closed: true, sceneCid: scene.sceneCid.slice(0, -1) + 'a' };

async function editor(...answers: (Response | ((edit: Edit) => Response))[]) {
	const changes: Edit[] = [];
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(request);

		if (input === '/oauth/players') return Response.json([]);

		if (
			input !== '/xrpc/at.motet.pilot.memberCharacters' &&
			input !== '/xrpc/at.motet.pilot.memberSceneEdit' &&
			input !== '/xrpc/at.motet.pilot.membership'
		)
			return Response.error();
		const edit: Edit = await request.json();

		if (edit.action !== 'status' && edit.action !== 'list') changes.push(edit);

		const reply = answers.shift();

		return reply instanceof Response ? reply : (reply?.(edit) ?? Response.error());
	});
	const onSaved = vi.fn();
	const onDenied = vi.fn();
	const onArchive = vi.fn();

	const screen = await render(SceneManagement, {
		actor,
		id,
		archived: false,
		disabled: false,
		onSaved,
		onDenied,
		onArchive
	});

	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Manage scene').click();

	return { screen, button, changes, requests, onSaved, onDenied, onArchive };
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A fresh write after a lost reply could replace another GM’s newer cast. An
// edit must keep the original role IDs but must not keep a removed player's role.
it('saves the reviewed cast order on a phone and retries exactly that edit, even after a later refusal', async () => {
	await page.viewport(360, 780);

	const { screen, button, changes, requests, onSaved } = await editor(
		Response.json(scene),
		Response.json({ actor, world, entries: [added] }),
		Response.json({ actor, world, entries: [added] }),
		Response.json(scene),
		Response.error(),
		Response.json(next),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(next),
		({ op }) => Response.json({ ...next, op })
	);

	await button(`Remove ${player} from cast`).click();
	await button('Choose characters').click();
	await screen.getByRole('button', { name: /Hazel/ }).click();
	await button(`Move ${guest} up`).click();
	await expect.element(button('Close scene')).toBeDisabled();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await button('Review cast').click();
	await expect.element(screen.getByText(/Removing assignments/)).toHaveTextContent(removed.name);
	expect(changes).toHaveLength(0);
	await button('Save cast').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(changes).toEqual([
		{
			actor,
			id,
			action: 'set',
			op: expect.any(String),
			swapRecord: scene.sceneCid,
			cast: [guest, actor],
			retainedRoles: [retained.id],
			memberCharacters: [{ id: added.id, revision: added.revision }]
		}
	]);

	for (let index = 1; index <= 2; index++) {
		await button('Check scene access').click();
		await expect.element(button('Retry same change')).toBeEnabled();
		expect(changes).toHaveLength(index);
		await button('Retry same change').click();
	}

	await expect.element(screen.getByText(/Change confirmed.*closed/)).toBeVisible();
	expect(onSaved).toHaveBeenCalledOnce();
	expect(changes).toEqual([changes[0], changes[0], changes[0]]);

	for (const request of requests) {
		expect(request.method).toBe('POST');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
	}

	const saved = JSON.stringify([
		requests.map(({ url }) => url),
		localStorage,
		sessionStorage,
		history.state,
		location.href
	]);

	for (const value of [id, player, guest, world, added.name, scene.sceneCid])
		expect(saved).not.toContain(value);
});

// Renaming a card after selection must not silently change the approved name
// or revision. The editor keeps the player but requires a fresh selection.
it('conceals an obsolete character and only submits its explicitly selected replacement', async () => {
	const updated = { ...added, name: 'Willow', revision: '3lkpm73o53k46' };
	const directory = { actor, world, entries: [updated] };

	const { screen, button, changes } = await editor(
		Response.json(scene),
		Response.json({ actor, world, entries: [added] }),
		Response.json(directory),
		Response.json(scene),
		Response.json(directory),
		Response.json(directory),
		Response.json(scene),
		({ op }) => Response.json({ ...next, op })
	);

	await button('Choose characters').click();
	await screen.getByRole('button', { name: /Hazel/ }).click();
	await button('Review cast').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/character changed/);
	await expect.element(button('Save cast')).not.toBeInTheDocument();
	expect(screen.container.innerHTML).not.toContain(added.name);
	await screen.getByRole('button', { name: /Willow/ }).click();
	await button('Review cast').click();
	await button('Save cast').click();
	await expect.element(screen.getByText(/Change confirmed/)).toBeVisible();
	expect(changes.map(({ memberCharacters }) => memberCharacters)).toEqual([
		[{ id: added.id, revision: updated.revision }]
	]);
});

// A stale edit must not acquire the new revision just because a status read succeeded.
it('keeps unsent additions for comparison instead of overwriting a concurrent change', async () => {
	await page.viewport(1100, 800);
	const { screen, button, changes } = await editor(Response.json(scene), Response.json(next));
	await screen.getByRole('textbox', { name: 'Add by player DID' }).fill(guest);
	await button('Review cast').click();
	await expect.element(screen.getByText('Unsaved cast · Open')).toBeVisible();
	await expect.element(screen.getByText('Current cast · Closed')).toBeVisible();
	await expect.element(screen.getByText(guest)).toBeVisible();
	await expect.element(button('Save cast')).not.toBeInTheDocument();
	vi.spyOn(window, 'confirm').mockReturnValue(false);
	await button('Discard changes and reload').click();
	await expect.element(screen.getByText(guest)).toBeVisible();
	expect(changes).toEqual([]);
});

// A management denial must hide even an unfinished manual entry. A new
// account in the same component must not inherit the previous draft.
it('restores a hidden cast only after another successful check for the same account', async () => {
	const { screen, button, onDenied } = await editor(
		Response.json(scene),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json(scene)
	);

	const field = screen.getByRole('textbox', { name: 'Add by player DID' });
	await field.fill(guest);
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent).not.toContain(player);
	expect(screen.container.querySelector('input')).toBeNull();
	hidden.mockRestore();
	screen.component.resume();
	await button('Check scene access').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(screen.container.innerHTML).not.toContain(removed.name);
	await expect.element(field).not.toBeInTheDocument();
	expect(onDenied).not.toHaveBeenCalled();
	await button('Check scene access').click();
	await expect.element(field).toHaveValue(guest);
	await screen.rerender({ actor: player });
	await expect.element(field).not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain(removed.name);
});

// Managing a cast doesn't grant roster access, even if a member response
// mistakenly includes other players. The owner may choose a member privately.
it('shows a private roster only on an explicit owner check, even for a closed scene', async () => {
	const roster = { membersOnly: true, members: [{ member: guest, revision: 'one' }] };

	const { screen, button } = await editor(
		Response.json(next),
		Response.json({ ...roster, status: 'member' }),
		Response.json({ ...roster, status: 'owner' })
	);

	await button('Choose from members').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(screen.container.textContent).not.toContain(guest);
	await button('Hide members').click();
	await button('Choose from members').click();
	await screen.getByRole('button', { name: new RegExp(`Add.*${guest}`) }).click();
	await expect.element(button(`Remove ${guest} from cast`)).toBeVisible();
	await expect.element(button('Reopen scene')).toBeDisabled();
});

// A reader denial or expired account must conceal the whole editor, not just
// disable its final button while leaving character names in the document.
it.each([401, 403])('retires the cast on lost scene access (%i)', async (status) => {
	const refusal =
		status === 401
			? new Response(null, { status })
			: Response.json({ error: 'ConsentRequired' }, { status });

	const { screen, button, changes, onDenied } = await editor(Response.json(scene), refusal);
	await button('Close scene').click();
	await expect.poll(() => onDenied.mock.calls.length).toBe(1);
	await expect.element(button('Manage scene')).not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain(removed.name);
	expect(changes).toEqual([]);
});

// Closing or reopening after another tab archived the World would bypass the freeze.
it.each([false, true])(
	'requires confirmation and a current scene before changing closed=%s',
	async (closed) => {
		const before = { ...scene, closed };
		const after = { ...next, closed: !closed };

		const { button, changes, onArchive, onSaved } = await editor(
			Response.json(before),
			Response.json(before),
			({ op }) => Response.json({ ...after, op }),
			Response.json(after),
			Response.json({ ...after, archived: true })
		);

		await button(closed ? 'Reopen scene' : 'Close scene').click();
		const confirm = button(closed ? 'Confirm reopen' : 'Confirm close');
		await expect.element(confirm).toBeEnabled();
		expect(changes).toHaveLength(0);
		await confirm.click();
		await expect.poll(() => onSaved.mock.calls.length).toBe(1);
		await button('Manage scene').click();
		await button(closed ? 'Close scene' : 'Reopen scene').click();
		await expect.poll(() => onArchive.mock.calls.length).toBe(1);
		await expect.element(button('Review cast')).not.toBeInTheDocument();
		expect(changes).toEqual([
			{
				actor,
				id,
				action: closed ? 'reopen' : 'close',
				op: expect.any(String),
				swapRecord: scene.sceneCid
			}
		]);
	}
);
