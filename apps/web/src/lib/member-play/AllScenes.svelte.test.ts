import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import AllScenes from './AllScenes.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const first = { label: 'Café', code: 'AA12345678', choice: 'a'.repeat(64) };
const second = { ...first, code: 'BB87654321', choice: 'b'.repeat(64) };
const unnamed = { code: '3D7EBCFAC0', choice: 'c'.repeat(64) };
const list = { actor, world, action: 'list' };

async function directory(...replies: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(new URL(input, location.origin), init));

		return replies.shift() ?? Response.error();
	});
	const onfailure = vi.fn();
	const onselect = vi.fn();
	const screen = await render(AllScenes, { actor, world, disabled: false, onselect, onfailure });
	const button = (name: string | RegExp) => screen.getByRole('button', { name });
	const filter = screen.getByRole('searchbox', { name: /this page by label or code/ });
	await button('Browse all scenes').click();

	return { screen, requests, button, filter, onfailure, onselect };
}

function bodies(requests: Request[]) {
	return Promise.all(requests.map((request) => request.json()));
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// A search must not treat a fallback, unexpected title or opaque choice as a label,
// send the filter to a server, or reserve the sole match on Enter.
it('filters only visible codes and shared labels without selecting or loading more', async () => {
	const { screen, button, filter, requests, onselect } = await directory(
		Response.json({ choices: [first, second, { ...unnamed, title: 'Aftermath' }], cursor: 'two' })
	);

	const status = screen.getByRole('status');
	await expect.element(status).toHaveTextContent(/this page only/);
	const a = button(/Café.*AA12345678/);
	const b = button(/Café.*BB87654321/);
	const c = button(/Unnamed scene.*3D7EBCFAC0/);
	await filter.fill('  CAFE\u0301  ');
	await expect.element(a).toBeVisible();
	await expect.element(b).toBeVisible();
	await expect.element(c).not.toBeInTheDocument();

	for (const term of ['Aftermath', 'Unnamed', first.choice]) {
		await filter.fill(term);
		await expect.element(status).toHaveTextContent(/No matches on this page/);
	}

	await filter.fill('7ebc');
	await expect.element(c).toBeVisible();
	await filter.fill(unnamed.code.toLowerCase());
	await userEvent.keyboard('{Enter}');
	await expect.element(status).toHaveTextContent(/1 of 3/);
	await expect.element(c).toBeVisible();
	await expect.element(button('More scenes')).toBeEnabled();
	expect(JSON.stringify([location.href, localStorage, sessionStorage]).toLowerCase()).not.toContain(
		unnamed.code.toLowerCase()
	);
	await userEvent.keyboard('{Escape}');
	await expect.element(a).toBeVisible();
	await expect.element(b).toBeVisible();
	expect(requests).toHaveLength(1);
	expect(onselect).not.toHaveBeenCalled();
});

// A refreshed page can use new choices even when codes and duplicate labels are unchanged.
it('crosses sparse pages explicitly and selects from the reread page, not cached results', async () => {
	const fresh = { ...second, choice: 'd'.repeat(64) };
	const pending = { id: crypto.randomUUID(), purpose: 'read', status: 'selected' };

	const { screen, button, filter, requests, onselect } = await directory(
		Response.json({ choices: [], cursor: 'two' }),
		Response.json({ choices: [first, second], cursor: 'three' }),
		Response.json({ choices: [] }),
		Response.json({ choices: [first, fresh], cursor: 'new-three' }),
		Response.json({ pending })
	);

	await filter.fill('bB87');
	await button('More scenes').click();
	await expect.element(button(/AA12345678/)).not.toBeInTheDocument();
	await button('More scenes').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent(/No scenes on this page/);
	await button('Previous scenes').click();
	await expect.element(screen.getByRole('heading', { name: 'All scenes' })).toHaveFocus();
	await expect.element(filter).toHaveValue('bB87');
	await button(/Café.*BB87654321/).click();
	await expect.poll(() => onselect.mock.calls).toEqual([[pending]]);
	expect(await bodies(requests)).toEqual([
		list,
		{ ...list, cursor: 'two' },
		{ ...list, cursor: 'three' },
		{ ...list, cursor: 'two' },
		{ actor, world, action: 'select', cursor: 'two', choice: fresh.choice }
	]);
});

// A failed list cannot reserve a scene or stand in for an empty page. A refusal
// invalidates the directory, even when a previous cursor was once accepted.
it('retries an unloaded page explicitly and drops its history on a roster refusal', async () => {
	const { screen, button, requests, onfailure } = await directory(
		Response.json({ choices: [first], cursor: 'two' }),
		new Response(null, { status: 503 }),
		Response.json({ choices: [second], cursor: 'three' }),
		Response.json({ choices: [] }),
		Response.json({ error: 'NotFound' }, { status: 404 }),
		Response.json({ choices: [unnamed] })
	);

	await button('More scenes').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(button(/Café/)).not.toBeInTheDocument();
	await expect.element(button('More scenes')).not.toBeInTheDocument();
	expect(onfailure).not.toHaveBeenCalled();
	await button('Retry this page').click();
	await button('More scenes').click();
	await button('Previous scenes').click();
	await expect.poll(() => onfailure.mock.calls).toMatchObject([[world, { status: 404 }]]);
	await expect.element(button('Retry this page')).not.toBeInTheDocument();
	await button('Browse all scenes').click();
	await expect.element(button(/Unnamed scene/)).toBeVisible();
	expect(await bodies(requests)).toEqual([
		list,
		{ ...list, cursor: 'two' },
		{ ...list, cursor: 'two' },
		{ ...list, cursor: 'three' },
		{ ...list, cursor: 'two' },
		list
	]);
});

// A cancelled lookup can finish after a fresh one. Neither its cursor nor its
// labels should replace the first page, and going back must follow the new route.
it('starts fresh after cancelling a list or jumping to the first scenes', async () => {
	const late = Promise.withResolvers<Response>();

	const { screen, button, filter, requests } = await directory(
		Response.json({ choices: [first], cursor: 'old' }),
		late.promise,
		Response.json({ choices: [second], cursor: 'two' }),
		Response.json({ choices: [], cursor: 'three' }),
		Response.json({ choices: [unnamed], cursor: 'fresh-two' }),
		Response.json({ choices: [] }),
		Response.json({ choices: [first] })
	);

	await filter.fill('Café');
	await button('More scenes').click();
	await button('Cancel').click();
	await expect.element(button('Browse all scenes')).toHaveFocus();
	await button('Browse all scenes').click();
	await expect.element(filter).toHaveValue('');
	late.resolve(Response.json({ choices: [first] }));
	await new Promise(requestAnimationFrame);
	await expect.element(button(/BB87654321/)).toBeVisible();
	await button('More scenes').click();
	await button('First scenes').click();
	await expect.element(button(/Unnamed scene/)).toBeVisible();
	await expect.element(button('Previous scenes')).not.toBeInTheDocument();
	await button('More scenes').click();
	await button('Previous scenes').click();
	await expect.element(button(/AA12345678/)).toBeVisible();
	await expect.element(screen.getByRole('searchbox')).not.toBeInTheDocument();
	expect(await bodies(requests)).toEqual([
		list,
		{ ...list, cursor: 'old' },
		list,
		{ ...list, cursor: 'two' },
		list,
		{ ...list, cursor: 'fresh-two' },
		list
	]);
});

// A fresh World or player must not receive the old filter or a late selection.
it.each([
	{ actor: 'did:plc:cccccccccccccccccccccccc' },
	{ world: 'did:plc:dddddddddddddddddddddddd' }
])('drops a pending selection when the directory changes to %o', async (change) => {
	const late = Promise.withResolvers<Response>();

	const { screen, button, filter, requests, onselect } = await directory(
		Response.json({ choices: [first], cursor: 'two' }),
		late.promise,
		Response.json({ choices: [second], cursor: 'new-two' })
	);

	await filter.fill('AA123');
	await button(/AA12345678/).click();
	await screen.rerender(change);
	await button('Browse all scenes').click();
	late.resolve(
		Response.json({ pending: { id: crypto.randomUUID(), purpose: 'read', status: 'selected' } })
	);
	await new Promise(requestAnimationFrame);
	await expect.element(filter).toHaveValue('');
	await expect.element(button(/BB87654321/)).toBeVisible();
	expect(onselect).not.toHaveBeenCalled();
	expect(await requests.at(-1)?.json()).toEqual({ ...list, ...change });
});
