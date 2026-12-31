import { page as app } from '$app/state';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
import PublicComposer from '../../routes/w/[world]/play/[scene]/PublicComposer.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const selection = '2a5a0225-6296-45f1-8c43-2af5f3519bde';
const id = '3lkpm73o53k42';
const revision = '3lkpm73o53k43';
const sheet = { id, revision, author: actor, name: 'Cedar' };
const next = { ...sheet, id: '3lkpm73o53k44', name: 'Flint' };

const lore = {
	page: id,
	title: 'Lower quay',
	revision,
	cid: 'v1',
	links: [],
	matches: true,
	stub: false
};

const safety = {
	revision,
	blocked: [],
	muted: [],
	words: ['Muted'],
	content: 'show',
	spoilers: 'warn'
};

const button = (name: string) => page.getByRole('button', { name, exact: true });
const editor = page.getByRole('textbox', { name: 'Write a post' });
const drawer = page.getByRole('dialog', { name: 'Writing references' });
const search = drawer.getByRole('searchbox');

function field() {
	const node = editor.element();

	if (!(node instanceof HTMLTextAreaElement)) throw new Error('Missing editor');

	return node;
}

function replies(handle: (url: URL, request: Request) => Promise<Response> | Response) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init?: RequestInit) => {
		const url = new URL(input, location.origin);
		const request = new Request(url, init);
		requests.push(request.clone());

		if (url.pathname.endsWith('.moderationSafety')) return Response.json(safety);

		return handle(url, request);
	});

	return requests;
}

beforeEach(() => {
	vi.spyOn(app, 'data', 'get').mockReturnValue({ session: { did: actor } });
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	localStorage.clear();
	sessionStorage.clear();
});

// Search inside a posting form must not submit or send the writer's selection to the server.
// A stale revision must not silently replace the page that was on screen.
it('links the chosen public page at the original cursor but refuses a changed version', async () => {
	await page.viewport(1280, 800);
	let cid = 'v1';

	const requests = replies((url) => {
		if (!url.pathname.endsWith('.getLore')) return Response.error();
		const body = 'Wind from the *north*.\n:::spoiler\nA hidden passage\n:::';

		return Response.json({ pages: [{ ...lore, cid }], current: { ...lore, cid, body, info: [] } });
	});

	const onpost = vi.fn();
	await render(PublicComposer, {
		author: actor,
		world,
		scene: 'coast',
		closed: false,
		blocked: false,
		onpost
	});
	const text = 'I remember the tide.';
	await editor.fill(text);
	const end = text.indexOf('the');
	field().setSelectionRange(end, end);
	await button('Lore').click();
	await search.fill('lOwEr');
	await userEvent.keyboard('{Control>}{Enter}{/Control}');
	await button('Lower quay').click();
	await expect.element(drawer.getByText('Wind from the north.')).toBeVisible();
	expect(drawer.element().textContent).not.toContain('hidden passage');
	cid = 'v2';
	await button('Insert reference link').click();
	await expect.element(drawer.getByRole('alert')).toHaveTextContent('unchanged');
	await button('Reload list').click();
	await button('Lower quay').click();
	await button('Insert reference link').click();
	const link = `[Lower quay](/w/${encodeURIComponent(world)}/lore?page=${id})`;
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue(text.slice(0, end) + link + text.slice(end));
	expect(field().selectionStart).toBe(end + link.length);
	expect(onpost).not.toHaveBeenCalled();

	for (const request of requests) {
		const url = new URL(request.url);
		expect(url.pathname).toMatch(/\.(moderationSafety|getLore)$/);
		expect(url.searchParams.has('q')).toBe(false);

		if (url.pathname.endsWith('.getLore')) expect(request.credentials).toBe('omit');
	}
});

// A lookup must not publish the post, change its character, or activate markup from a sheet.
it('checks the complete public card for muted words and quotes literal text without losing the speaker', async () => {
	const uri = `at://${actor}/at.motet.pilot.character/${id}`;
	const card = { uri, rkey: id, cid: 'v1', name: sheet.name, summary: '#show [sails]' };

	const hidden = {
		...card,
		name: 'Vine',
		sheet: { motive: 'Muted secret' },
		rkey: next.id,
		uri: `at://${actor}/at.motet.pilot.character/${next.id}`
	};

	const requests = replies((url) => {
		if (url.pathname.endsWith('.listCharacters'))
			return Response.json({ characters: [card, hidden] });

		if (url.pathname.endsWith('.getCharacter')) return Response.json(card);

		return Response.error();
	});

	await render(PublicComposer, {
		author: actor,
		world,
		scene: 'coast',
		characters: [{ author: actor, uri, name: sheet.name }],
		closed: false,
		blocked: false,
		onpost: vi.fn()
	});
	await editor.fill('The lantern');
	field().setSelectionRange(4, 11);
	await button('Sheets').click();
	await button('My sheets').click();
	await expect.element(drawer.getByText('Vine')).not.toBeInTheDocument();
	await drawer.getByRole('button', { name: /Cedar/ }).click();
	await button('Quote Summary').click();
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue('“\\#show \\[sails\\]”\n\nThe lantern');
	expect(field().value.slice(field().selectionStart, field().selectionEnd)).toBe('lantern');
	await expect.element(page.getByRole('combobox', { name: 'Character' })).toHaveValue(uri);

	for (const request of requests.filter((r) => !r.url.includes('listWorldCharacters')))
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
});

// A second composer or a link to a private resource would lose the selection or expose it.
it('keeps the expanded mobile draft, role and roll while using only private reads', async () => {
	await page.viewport(320, 740);
	const original = location.href;

	const requests = replies(async (url, request) => {
		const { action } = await request.json();

		if (url.pathname.endsWith('.memberCharacters')) {
			const entry = {
				...sheet,
				summary: 'Cedar grew up by the river.',
				sheet: { motive: 'Find the ferryman' }
			};

			return Response.json({ actor, world, entries: action === 'list' ? [sheet, next] : [entry] });
		}

		if (url.pathname.endsWith('.memberLore'))
			return Response.json({
				actor,
				world,
				canEdit: false,
				pages: [lore],
				current: action === 'list' ? undefined : { ...lore, body: 'R'.repeat(800), info: [] }
			});

		return Response.error();
	});

	await render(MemberPostControls, { actor, world, selection, memberRoles: [sheet, next] });
	await button('Full editor').click();
	const role = page.getByRole('combobox', { name: 'Character' });
	await role.selectOptions(next.id);
	await button('Add roll').click();
	const text = 'We meet at  tonight.';
	await editor.fill(text);
	const offset = text.indexOf(' tonight');
	field().setSelectionRange(offset, offset);
	expect(requests).toEqual([]);
	await button('Sheets').click();
	await search.fill('cedAr');
	await userEvent.keyboard('{Enter}');
	await expect.element(drawer.getByText('Flint')).not.toBeInTheDocument();
	await drawer.getByRole('button', { name: /Cedar/ }).click();
	await button('Quote Motivation').click();
	const quote = '“Find the ferryman”\n\n';
	await expect.element(editor).toHaveValue(quote + text);
	expect(field().selectionStart).toBe(quote.length + offset);
	await button('Lore').click();
	await button('Lower quay').click();
	await expect.element(button('Insert name')).toBeVisible();
	const panel = drawer.getByRole('region', { name: 'Reference entries' }).element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	await button('Insert name').click();
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue(`${quote}We meet at Lower quay tonight.`);
	await expect.element(role).toHaveValue(next.id);
	await expect.element(button('Remove roll')).toBeVisible();
	await expect.element(button('Close full editor')).toBeVisible();
	expect(location.href).toBe(original);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toMatch(
		/ferryman|Lower quay|tonight|cedAr/
	);

	for (const request of requests) {
		expect(request.method).toBe('POST');
		expect(request.url).toMatch(/\.(memberCharacters|memberLore|moderationSafety)$/);
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(await request.text()).not.toMatch(/cedAr|ferryman|tonight|Lower quay|"q"/);
	}
});

// A request may finish after a tab is hidden or scene access changes, even when aborted.
it('drops a late private insert after suspension and never restores the old entry', async () => {
	const late = Promise.withResolvers<Response>();
	const pending = Promise.withResolvers<void>();
	const entry = { ...sheet, summary: 'Private oath' };
	const detail = { actor, world, entries: [entry] };
	let checked = false;
	replies(async (_url, request) => {
		const { action } = await request.json();

		if (action === 'list') return Response.json({ actor, world, entries: [sheet] });

		if (!checked) {
			checked = true;

			return Response.json(detail);
		}

		pending.resolve();

		return late.promise;
	});
	const screen = await render(MemberPostControls, { actor, world, selection });
	await editor.fill('Original');
	await button('Sheets').click();
	await drawer.getByRole('button', { name: /Cedar/ }).click();
	await button('Quote Summary').click();
	await pending.promise;
	await screen.rerender({ selection: null, pausedSelection: selection });
	await screen.rerender({ selection });
	late.resolve(Response.json(detail));
	await button('Sheets').click();
	await expect.element(drawer.getByText('Cedar')).toBeVisible();
	expect(document.body.textContent).not.toContain(entry.summary);
	await userEvent.keyboard('{Escape}');
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue('Original');
});

// A formerly readable page is not permission to insert after removal. A switch must
// remove even a still-visible name, not merely disable the drawer’s buttons.
it('discards revoked Lore and conceals the next list immediately when the account changes', async () => {
	let reads = 0;
	replies(async (_url, request) => {
		const { action } = await request.json();
		const index = { actor, world, canEdit: false, pages: [lore] };

		if (action === 'list') return Response.json(index);

		if (reads++ > 0) return Response.json({ error: 'Forbidden' }, { status: 403 });

		return Response.json({ ...index, current: { ...lore, body: 'Summer solstice', info: [] } });
	});
	await render(MemberPostControls, { actor, world, selection });
	await editor.fill('Original');
	await button('Lore').click();
	await button('Lower quay').click();
	await expect.element(drawer.getByText('Summer solstice')).toBeVisible();
	await button('Quote Page text').click();
	await expect.element(drawer.getByRole('alert')).toHaveTextContent('unchanged');
	expect(document.body.textContent).not.toContain('Summer solstice');
	await button('Reload list').click();
	await expect.element(button('Lower quay')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	expect(document.body.textContent).not.toContain('Lower quay');
	await expect.element(editor).toHaveValue('Original');
	await expect.element(button('Lore')).toBeDisabled();
});

// A different device can revoke a cookie without sending a browser event while a public
// projection is loading. Do not display the result under the former reader's settings.
it('rejects a public result if the account expires before it is released', async () => {
	let signedIn = true;
	vi.stubGlobal('fetch', async (input: string) => {
		if (input.endsWith('.moderationSafety'))
			return signedIn
				? Response.json(safety)
				: Response.json({ error: 'AuthRequired' }, { status: 401 });
		signedIn = false;

		return Response.json({ pages: [lore] });
	});
	await render(PublicComposer, {
		author: actor,
		world,
		scene: 'coast',
		closed: false,
		blocked: false,
		onpost: vi.fn()
	});
	await editor.fill('Waiting');
	await button('Lore').click();
	await expect.element(button('Lore')).toBeDisabled();
	expect(document.body.textContent).not.toContain('Lower quay');
	await expect.element(editor).toHaveValue('Waiting');
});

// The saved CRLF counts as one in selectionEnd. Replacing the LF-normalized value
// would silently change every line ending on the next save.
it('inserts after a selection without overwriting the selected words or saved line endings', async () => {
	const body = 'Nightfall\r\nMeet \r\nsoon';
	let saved = '';
	replies(async (url, request) => {
		if (url.pathname.endsWith('.memberCharacters'))
			return Response.json({ actor, world, entries: [sheet] });
		const draft = await request.json();

		if (draft.action === 'save') saved = draft.body;

		return Response.json({
			id: selection,
			revision: crypto.randomUUID(),
			body: draft.action === 'get' ? body : undefined
		});
	});
	await render(MemberPostControls, { actor, world, selection, protectedDraft: true });
	await button('Load draft').click();
	await expect.element(editor).toHaveValue('Nightfall\nMeet \nsoon');
	field().setSelectionRange(10, 15, 'backward');
	await button('Sheets').click();
	await drawer.getByRole('button', { name: /Cedar/ }).click();
	await button('Insert name').click();
	await expect.element(editor).toHaveValue('Nightfall\nMeet Cedar\nsoon');
	await button('Save draft').click();
	await button('Replace saved draft').click();
	await expect.poll(() => saved).toBe('Nightfall\r\nMeet Cedar\r\nsoon');
});

// Hiding a private scene removes its confirmed World. Unmounting its notebook too
// would lose unsaved changes; retaining a visible textarea would expose them.
it('conceals edits on pause and resumes notes separately from the original draft', async () => {
	const requests = replies(() =>
		Response.json({ actor, world, action: 'get', revision: selection })
	);

	const screen = await render(MemberPostControls, { actor, world, selection });
	const notes = page.getByRole('textbox', { name: 'Notebook text' });
	await editor.fill('Scene draft');
	await button('My notes').click();
	await notes.fill('Only in my notebook');
	await screen.rerender({ selection: null, pausedSelection: selection, world: undefined });
	await expect.element(notes).not.toBeInTheDocument();
	await screen.rerender({ world, selection });
	await expect.element(editor).toHaveValue('Scene draft');
	await expect.element(notes).not.toBeInTheDocument();
	expect(requests).toHaveLength(1);
	await button('Resume notes').click();
	await expect.element(notes).toHaveValue('Only in my notebook');
	await expect.element(editor).toHaveValue('Scene draft');

	for (const request of requests) {
		expect(request.url).toMatch(/\.playerNotes$/);
		expect(await request.json()).toEqual({ actor, world, action: 'get' });
	}
});
