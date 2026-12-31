import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import MemberLore from './MemberLore.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const props = { actor, world, archived: false };

const first = {
	page: '3mbw7n5hz2222',
	revision: '3mbw7n5hz2223',
	title: 'The teal gate',
	updatedAt: '2026-02-04T08:13:00Z',
	links: [],
	matches: true,
	stub: false
};

const second = {
	...first,
	title: 'Sunken palace',
	page: '3mbw7n5hz2224',
	revision: '3mbw7n5hz2225'
};

const library = { actor, world, canEdit: true, pages: [first] };
const current = { ...first, body: 'Riddles in the lock.', info: [] };

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A public search form, reader or picker would leak a search, a private target or a linked World to another route.
it('keeps archive searches and related pages inside the same private World, with public links inert', async () => {
	const match = { ...first, links: [second.page] };

	const book = {
		actor,
		world,
		canEdit: false,
		archived: true,
		pages: [match, { ...second, matches: false }]
	};

	const q = 'goldfinch';
	const body = `A *goldfinch*. [Outside](/w/${encodeURIComponent(world)}/lore?page=${second.page})`;

	const responses = [
		book,
		book,
		{ ...book, current: { ...match, body, info: [] } },
		{ ...book, current: { ...second, body: 'The gardens below.', info: [] } }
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
	const screen = await render(MemberLore, props);
	await screen.getByRole('searchbox').fill(q);
	await screen.getByRole('button', { name: 'Search lore' }).click();
	await expect.element(screen.getByText('1 match')).toBeVisible();
	const tree = screen.getByRole('tree');
	await expect.element(tree.getByText(second.title)).not.toBeInTheDocument();
	await tree.getByText(first.title).click();
	const article = screen.getByRole('article');
	await expect.element(article.getByText(q, { exact: true })).toBeVisible();
	await expect.element(screen.getByRole('link')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'Edit page' })).not.toBeInTheDocument();
	await article.getByRole('button', { name: second.title }).click();
	await expect.element(article.getByText('The gardens below.')).toBeVisible();
	const route = { target: '/xrpc/at.motet.pilot.memberLore', method: 'POST', account: actor };
	expect(requests).toEqual([
		{ ...route, body: { actor, world, action: 'list' } },
		{ ...route, body: { actor, world, action: 'list', q } },
		{ ...route, body: { actor, world, action: 'get', q, page: first.page } },
		{ ...route, body: { actor, world, action: 'get', q, page: second.page } }
	]);
	expect(
		JSON.stringify([location.href, history.state, localStorage, sessionStorage])
	).not.toContain(q);
});

// Back must not replay old text, reset the search, or leave keyboard users at a removed button.
it('reads the renamed page and its search results afresh on a phone', async () => {
	await page.viewport(375, 780);
	const q = 'riddles';
	const child = { ...second, parent: first.page, matches: false };
	const book = { ...library, canEdit: false, pages: [first, child] };
	const renamed = { ...first, title: 'The bronze door', revision: '3mbw7n5hz2226' };
	const latest = { ...book, pages: [renamed, child] };
	const body = 'Riddles in the stone.';

	const requests = replies(
		Response.json(book),
		Response.json(book),
		Response.json({ ...book, current }),
		Response.json({ ...book, current: { ...child, body: 'Below the gate.', info: [] } }),
		Response.json({ ...latest, current: { ...renamed, body, info: [] } }),
		Response.json({ ...latest, pages: [renamed, { ...child, matches: true }] })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('searchbox').fill(q);
	await userEvent.keyboard('{Enter}');
	await expect.element(screen.getByText('1 match')).toBeVisible();
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('article').getByRole('button', { name: child.title }).click();
	const reader = screen.getByRole('region', { name: 'Lore reader' });
	await expect.element(reader.getByText('Below the gate.')).toBeVisible();
	await expect.element(reader).toHaveFocus();
	await userEvent.tab();
	await expect.element(screen.getByRole('button', { name: 'Back to last page' })).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(reader.getByText(body)).toBeVisible();
	await expect.element(reader.getByRole('heading', { name: renamed.title })).toBeVisible();
	await expect.element(reader).toHaveFocus();
	await userEvent.tab();
	await expect.element(screen.getByRole('button', { name: 'Back to results' })).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(screen.getByRole('navigation', { name: 'Lore pages' })).toHaveFocus();
	await expect.element(screen.getByText('2 matches')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('searchbox')).toHaveValue(q);
	expect(requests.slice(4)).toEqual([
		{ actor, world, action: 'get', page: first.page, q },
		{ actor, world, action: 'list', q }
	]);
	const stored = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of [first.page, second.page, renamed.title, body, q])
		expect(stored).not.toContain(value);
});

const gate = { ...first, links: [second.page] };
const linked = { ...library, pages: [gate, second] };
const gateRead = { ...linked, current: { ...current, ...gate } };
const palaceRead = { ...linked, current: { ...second, body: 'The gardens below.', info: [] } };

async function followLink(...responses: Response[]) {
	const requests = replies(
		Response.json(linked),
		Response.json(gateRead),
		Response.json(palaceRead),
		...responses
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('article').getByRole('button', { name: second.title }).click();
	await expect.element(screen.getByText(palaceRead.current.body)).toBeVisible();
	const back = screen.getByRole('button', { name: 'Back to last page' });

	return { screen, requests, back };
}

// Pushing the page we just left on Back would trap readers in a two-page loop.
it('unwinds a backlink cycle once and skips a page deleted from the new index', async () => {
	const { screen, back } = await followLink(
		Response.json(gateRead),
		Response.json(palaceRead),
		Response.json(gateRead),
		Response.json({ ...palaceRead, pages: [second] })
	);

	const article = screen.getByRole('article');
	await article.getByRole('button', { name: first.title }).click();
	await expect.element(article.getByText(current.body)).toBeVisible();
	await back.click();
	await expect.element(article.getByText(palaceRead.current.body)).toBeVisible();
	await back.click();
	await expect.element(article.getByText(current.body)).toBeVisible();
	await expect.element(back).not.toBeInTheDocument();
	await article.getByRole('button', { name: second.title }).click();
	await expect.element(article.getByText(palaceRead.current.body)).toBeVisible();
	await expect.element(back).not.toBeInTheDocument();
});

// A tab switch should neither lose the current page nor bring back its cached text.
it('rereads just the current page on tab return and clears the old trail', async () => {
	const body = 'New steps descend into the gardens.';
	const latest = { ...palaceRead, current: { ...palaceRead.current, body } };
	const { screen, requests, back } = await followLink(Response.json(latest));
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(palaceRead.current.body);
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(screen.getByText(body)).toBeVisible();
	await expect.element(back).not.toBeInTheDocument();
	expect(requests.slice(3)).toEqual([{ actor, world, action: 'get', page: second.page }]);
});

// A known page ID is not a grant. A failed Back must close even the page we came from.
it('conceals the reader after a refused Back and rechecks the list without a stale target', async () => {
	const { screen, back, requests } = await followLink(
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json(linked)
	);

	await back.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('tree')).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Check Lore access' }).click();
	await expect.element(screen.getByRole('tree')).toBeVisible();
	expect(requests.at(-1)).toEqual({ actor, world, action: 'list' });
});

// Restoring the old props alone must not bring back pages after switching accounts or Worlds.
it.each(['actor', 'world'])(
	'requires fresh access after switching %s and returning',
	async (field) => {
		const { screen, back, requests } = await followLink(Response.json(linked));
		await screen.rerender({ [field]: 'did:plc:cccccccccccccccccccccccc' });
		await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
		await screen.rerender(props);
		await expect.element(back).not.toBeInTheDocument();
		await screen.getByRole('button', { name: 'Check Lore access' }).click();
		await expect.element(screen.getByRole('tree')).toBeVisible();
		expect(requests.at(-1)).toEqual({ actor, world, action: 'list' });
	}
);

// A new operation key after a timeout could create a second page; a public editor could persist the prose.
it('previews locally and retries only the frozen page after losing a save receipt', async () => {
	const requests = replies(
		Response.json({ ...library, pages: [] }),
		new Response(null, { status: 504 }),
		Response.json({ ...library, current })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('button', { name: 'New page' }).click();
	await screen.getByRole('textbox', { name: 'Title' }).fill(current.title);
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill(current.body);
	await screen.getByRole('button', { name: 'Preview' }).click();
	await expect.element(screen.getByRole('article').getByText(current.body)).toBeVisible();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Save page' }).click();
	await screen.getByRole('button', { name: 'Back to editing' }).click();
	await expect.element(text).toBeDisabled();
	await screen.getByRole('button', { name: 'Retry same change' }).click();
	await expect.element(screen.getByRole('heading', { name: current.title })).toBeVisible();
	expect(requests[1]).toEqual({
		actor,
		world,
		action: 'create',
		op: expect.any(String),
		content: { title: current.title, body: current.body, links: [], info: [] }
	});
	expect(requests[2]).toEqual(requests[1]);
	expect(
		JSON.stringify([localStorage, sessionStorage, history.state, location.href])
	).not.toContain(current.body);
});

// A deleted parent should not force the author to discard a refused new page.
it('refreshes the tree without rebasing or losing a new page after its parent disappears', async () => {
	const requests = replies(
		Response.json(library),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ ...library, pages: [] }),
		Response.json({ ...library, pages: [second], current: { ...current, ...second } })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('button', { name: 'New page' }).click();
	await screen.getByRole('textbox', { name: 'Title' }).fill(second.title);
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill(current.body);
	const parent = screen.getByRole('combobox', { name: 'Parent page' });
	await parent.selectOptions(first.page);
	const save = screen.getByRole('button', { name: 'Save page' });
	await save.click();
	await screen.getByRole('button', { name: 'Refresh pages' }).click();
	await expect.element(text).toHaveValue(current.body);
	await expect.element(parent).toBeEnabled();
	await parent.selectOptions('');
	await save.click();
	await expect.element(screen.getByRole('heading', { name: second.title })).toBeVisible();
	expect(requests[1]).toMatchObject({ action: 'create', content: { parent: first.page } });
	expect(requests[2]).toEqual({ actor, world, action: 'list' });
	expect(requests[3]).toMatchObject({
		action: 'create',
		content: { title: second.title, body: current.body }
	});
});

// An earlier create may have succeeded before a subsequent edit made its receipt stale.
it('never offers a second create after a lost response and a conflicting retry', async () => {
	const requests = replies(
		Response.json(library),
		Response.error(),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('button', { name: 'New page' }).click();
	await screen.getByRole('textbox', { name: 'Title' }).fill(second.title);
	const save = screen.getByRole('button', { name: 'Save page' });
	await save.click();
	const retry = screen.getByRole('button', { name: 'Retry same change' });
	await retry.click();
	await expect.element(retry).toBeEnabled();
	await expect.element(save).toBeDisabled();
	expect(requests[2]).toEqual(requests[1]);
});

// Replacing the draft or silently rebasing the save would lose one writer's work.
it('shows a newer revision alongside the draft without letting a stale edit overwrite it', async () => {
	const latest = { ...first, revision: second.revision };
	const body = 'New, shared text.';

	const requests = replies(
		Response.json(library),
		Response.json({ ...library, current }),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ ...library, pages: [latest], current: { ...current, ...latest, body } })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('button', { name: 'Edit page' }).click();
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill('Unfinished passage.');
	const save = screen.getByRole('button', { name: 'Save page' });
	await save.click();
	await screen.getByRole('button', { name: 'Compare latest page' }).click();
	await expect.element(screen.getByText(body)).toBeVisible();
	await expect.element(save).toBeDisabled();
	vi.spyOn(window, 'confirm').mockReturnValue(false);
	await screen.getByRole('button', { name: 'Cancel' }).click();
	await expect.element(text).toHaveValue('Unfinished passage.');
	expect(requests[2]).toMatchObject({ action: 'save', page: first.page, revision: first.revision });
	expect(requests).toHaveLength(4);
});

// Restoring the editor before the access read finishes would expose the draft even when membership was revoked.
it('conceals the entire page on tab loss and never restores the form on a refused recheck', async () => {
	replies(
		Response.json(library),
		Response.json({ ...library, current }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);
	const screen = await render(MemberLore, props);
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('button', { name: 'Edit page' }).click();
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill('Never share this draft.');
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.querySelector('textarea')).toBeNull();
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(text).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain(first.title);
});

// A tab can become visible before sign-in finishes. Neither that event nor
// checking the account alone permits showing or resending the old draft.
it('locks the tab on a signed-out save and keeps the edit until Lore confirms access again', async () => {
	const requests = replies(
		Response.json({ ...library, pages: [] }),
		Response.json({ error: 'AuthRequired' }, { status: 401 })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('button', { name: 'New page' }).click();
	await screen.getByRole('textbox', { name: 'Title' }).fill(current.title);
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill(current.body);
	const stale = vi.fn();
	window.addEventListener('motet:stale-account', stale, { once: true });
	await screen.getByRole('button', { name: 'Save page' }).click();
	await expect.poll(() => stale.mock.calls.length).toBe(1);
	await expect.element(text).not.toBeInTheDocument();

	const access = Promise.withResolvers<Response>();
	const check = vi.fn(() => access.promise);
	vi.stubGlobal('fetch', check);
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	document.dispatchEvent(new Event('visibilitychange'));
	expect(check).not.toHaveBeenCalled();
	screen.component.resume();
	await expect.element(text).not.toBeInTheDocument();
	access.resolve(Response.json({ ...library, pages: [] }));
	await expect.element(text).toHaveValue(current.body);
	await expect.element(text).toBeDisabled();
	const retried = replies(Response.json({ ...library, current }));
	await screen.getByRole('button', { name: 'Retry same change' }).click();
	await expect.element(screen.getByRole('heading', { name: current.title })).toBeVisible();
	expect(retried).toEqual([requests[1]]);
});

// A successful response for another account or World must not reopen an earlier editor.
it.each(['world', 'actor'])(
	'leaves private work concealed on a mismatched %s recheck',
	async (field) => {
		const other = 'did:plc:cccccccccccccccccccccccc';
		const wrong = { ...library, [field]: other, pages: [second] };
		replies(Response.json(library), Response.json(wrong));
		const screen = await render(MemberLore, props);
		await screen.getByRole('button', { name: 'New page' }).click();
		const text = screen.getByRole('textbox', { name: 'Page text' });
		await text.fill('A private idea.');
		window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }));
		window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(text).not.toBeInTheDocument();
		expect(document.body.textContent).not.toContain(second.title);
	}
);

const live = { ...first, revision: '3mbw7n5hz2227' };
const pages = { ...library, pages: [live] };
const newest = { ...current, ...live, keepVersion: true };
const openPage = { ...pages, current: newest };

const previous = {
	...newest,
	revision: first.revision,
	updatedAt: '2026-02-02T10:14:00Z',
	body: 'Lost keys in the gatehouse.'
};

// A loose restore could send the wrong preview or overwrite a concurrent change after losing the receipt.
it('requests one older version at a time and retries only the confirmed source against the live edit', async () => {
	await page.viewport(375, 780);
	const older = { ...previous, revision: first.page, body: 'The first iron key.' };
	const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true);
	const restored = { ...live, revision: '3mbw7n5hz222a' };

	const requests = replies(
		Response.json(pages),
		Response.json(openPage),
		Response.json({ ...openPage, previous, more: true }),
		Response.json({ ...openPage, previous: older, more: false }),
		new Response(null, { status: 504 }),
		Response.json({ ...pages, pages: [restored], current: { ...older, ...restored } })
	);

	const screen = await render(MemberLore, props);
	await screen.getByRole('tree').getByText(first.title).click();
	await expect.element(screen.getByText(newest.body)).toBeVisible();
	expect(requests).toHaveLength(2);
	await screen.getByRole('button', { name: 'Version history' }).click();
	await expect.element(screen.getByText(previous.body)).toBeVisible();
	await screen.getByRole('button', { name: 'Older version' }).click();
	await expect.element(screen.getByText(older.body)).toBeVisible();
	await expect.element(screen.getByText(previous.body)).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Older version' }))
		.not.toBeInTheDocument();
	const restore = screen.getByRole('button', { name: 'Restore as new edit' });
	await restore.click();
	expect(confirm).toHaveBeenCalledWith(expect.stringContaining(older.revision));
	expect(requests).toHaveLength(4);
	const choice = screen.getByRole('checkbox', { name: /Keep this new version/ });
	await expect.element(choice).not.toBeChecked();
	await choice.click();
	await restore.click();
	await screen.getByRole('button', { name: 'Retry same change' }).click();
	await expect.element(screen.getByRole('button', { name: 'Edit page' })).toBeVisible();
	await expect.element(screen.getByText(older.body)).toBeVisible();
	const target = { actor, world, page: live.page, revision: live.revision };
	expect(requests.slice(2, 4)).toEqual([
		{ ...target, action: 'history' },
		{ ...target, action: 'history', before: previous.revision }
	]);
	expect(requests[4]).toEqual({
		...target,
		action: 'restore',
		source: older.revision,
		content: { title: older.title, body: older.body, info: [], links: [] },
		keepVersion: true,
		op: expect.any(String)
	});
	expect(requests[5]).toEqual(requests[4]);
	const stored = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of [previous.body, older.body, older.revision])
		expect(stored).not.toContain(value);
});

// Returning from a hidden tab must not resurrect a shared version or fetch it again without consent.
it('hides archived history immediately and reopens only the live page after a tab switch', async () => {
	const archived = { ...openPage, canEdit: false, archived: true };

	const requests = replies(
		Response.json({ ...pages, canEdit: false, archived: true }),
		Response.json(archived),
		Response.json({ ...archived, previous, more: false }),
		Response.json(archived)
	);

	const screen = await render(MemberLore, { ...props, archived: true });
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('button', { name: 'Version history' }).click();
	await expect.element(screen.getByText(previous.body)).toBeVisible();
	await expect.element(screen.getByRole('button', { name: /Restore/ })).not.toBeInTheDocument();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(previous.body);
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(screen.getByText(current.body)).toBeVisible();
	await expect.element(screen.getByText(previous.body)).not.toBeInTheDocument();
	expect(requests.slice(3)).toEqual([{ actor, world, page: live.page, action: 'get' }]);
});

// A response for another tab or an unshared revision must not become a preview or a restore target.
it.each([
	{ ...openPage, previous: { ...previous, page: second.page } },
	{ ...openPage, previous: { ...previous, keepVersion: undefined } },
	{ ...library, current, previous }
])('rejects history that does not match the reviewed page and choice (#%#)', async (wrong) => {
	replies(Response.json(pages), Response.json(openPage), Response.json({ ...wrong, more: false }));
	const screen = await render(MemberLore, props);
	await screen.getByRole('tree').getByText(first.title).click();
	await screen.getByRole('button', { name: 'Version history' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('article')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('tree')).not.toBeInTheDocument();
});
