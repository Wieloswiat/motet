import { page as app } from '$app/state';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import YourData from '../../routes/settings/YourData.svelte';
import PlayerNotes from './PlayerNotes.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const first = '2a5a0225-6296-45f1-8c43-2af5f3519bde';
const second = 'c0d26c34-6ed6-4b30-9401-b134d7e35e02';
const third = '09941936-2786-4883-ab00-24268a6eefb3';
const get = { actor, world, action: 'get' };
const saved = { ...get, body: 'See the keeper after dark.', revision: first };
const edits = 'Meet the keeper at dawn.';
const editor = page.getByRole('textbox', { name: 'Notebook text' });
const button = (name: string) => page.getByRole('button', { name, exact: true });

beforeEach(() => {
	vi.spyOn(app, 'data', 'get').mockReturnValue({ session: { did: actor } });
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A dropped reply might follow a commit. Blindly resending it could
// replace edits from a second device without ever showing them here.
it('keeps unsaved notes and waits for comparison before using a new revision', async () => {
	await page.viewport(375, 780);
	const other = { ...saved, revision: second, body: 'Take the west road.' };

	const requests = replies(
		Response.json(saved),
		Response.error(),
		Response.json(other),
		Response.json({ actor, world, action: 'save', revision: third })
	);

	await render(PlayerNotes, { actor, world, membersOnly: true });
	expect(requests).toEqual([]);
	await button('My notes').click();
	await editor.fill(edits);
	expect(requests).toEqual([get]);
	await button('Save notes').click();
	await expect.element(button('Save notes')).not.toBeInTheDocument();
	await button('Check saved notes').click();
	await expect.element(editor).toHaveValue(edits);
	await expect.element(page.getByText(other.body)).toBeVisible();
	await expect.element(button('Save notes')).not.toBeInTheDocument();
	await button('Keep my edits').click();
	await button('Save notes').click();
	await expect.element(button('Save notes')).toBeDisabled();
	const save = { actor, world, action: 'save', membersOnly: true, body: edits };
	expect(requests).toEqual([get, { ...save, revision: first }, get, { ...save, revision: second }]);
	expect(
		JSON.stringify([location.href, history.state, localStorage, sessionStorage])
	).not.toContain(edits);
});

// A newly visible tab may belong to a different player. Do not redisplay
// unsaved edits on focus or let a late save put them back after a switch.
it('conceals work until a fresh read and discards late results after account loss', async () => {
	const late = Promise.withResolvers<Response>();
	let calls = 0;
	vi.stubGlobal('fetch', () => (++calls < 3 ? Response.json(saved) : late.promise));
	await render(PlayerNotes, { actor, world });
	await button('My notes').click();
	await editor.fill(edits);
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(editor).not.toBeInTheDocument();
	expect(calls).toBe(1);
	await button('Resume notes').click();
	await expect.element(editor).toHaveValue(edits);
	await button('Keep my edits').click();
	await button('Save notes').click();
	expect(calls).toBe(3);
	window.dispatchEvent(new Event('motet:stale-account'));
	late.resolve(Response.json({ actor, world, action: 'save', revision: second }));
	await expect.element(editor).not.toBeInTheDocument();
	await expect.element(button('Resume notes')).not.toBeInTheDocument();
	await expect.element(page.getByText(saved.body)).not.toBeInTheDocument();
});

// Recovery must not depend on loading a departed World's member roster,
// expose its identifier in a URL, or link old notes to a newly entered ID.
it('recovers and deletes only the selected account’s notes through Settings', async () => {
	await page.viewport(1280, 800);

	const responses = [
		saved,
		{ ...saved, world: actor },
		saved,
		{ actor, world, action: 'delete', revision: second }
	];

	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push({
			target: input,
			method: request.method,
			account: request.headers.get('X-Motet-Account'),
			body: await request.json()
		});

		return Response.json(responses.shift());
	});
	await render(YourData, { did: actor });
	const id = page.getByRole('textbox', { name: 'World ID' });
	const copy = page.getByRole('textbox', { name: 'Saved notes' });
	await id.fill(world);
	expect(requests).toEqual([]);
	await button('Load notes').click();
	await expect.element(copy).toHaveValue(saved.body);
	await expect.element(button('Save notes')).not.toBeInTheDocument();
	await id.fill('did:web:elsewhere.example');
	await expect.element(copy).not.toBeInTheDocument();
	await button('Load notes').click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	await expect.element(copy).not.toBeInTheDocument();
	await id.fill(world);
	await button('Load notes').click();
	vi.stubGlobal('confirm', () => true);
	await button('Delete notes').click();
	await expect.element(copy).not.toBeInTheDocument();
	const route = { target: '/xrpc/at.motet.pilot.playerNotes', method: 'POST', account: actor };
	expect(requests).toEqual(
		[
			get,
			{ ...get, world: 'did:web:elsewhere.example' },
			get,
			{ actor, world, action: 'delete', revision: first }
		].map((body) => ({ ...route, body }))
	);
	expect(
		JSON.stringify([location.href, history.state, localStorage, sessionStorage])
	).not.toContain(world);
});
