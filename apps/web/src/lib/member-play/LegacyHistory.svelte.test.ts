import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import '../../app.css';
import LegacyHistory from './LegacyHistory.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const scope = { actor, world };
const scene = 'low-tide';
const title = 'Beyond the reef';
const directory = { ...scope, scenes: [{ scene, title }], places: [] };

const body =
	'The signal [chart](/w/did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa) <img src="https://example.net/map">';

const post = {
	place: { epoch: 0, seq: 2 },
	kind: 'post',
	author: actor,
	register: 'in-character',
	body
};

const thread = { ...directory, places: [post] };
const browse = page.getByRole('button', { name: 'Browse earlier scenes' });
const select = page.getByRole('button', { name: title });
const next = page.getByRole('button', { name: 'Next page' });

function replies(...pages: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];

	const safety = {
		revision: 'now',
		blocked: [other],
		muted: [],
		words: ['deep snow'],
		content: 'warn',
		spoilers: 'warn'
	};

	vi.stubGlobal('fetch', (input: string, init: RequestInit) => {
		if (input.endsWith('.moderationSafety')) return Response.json(safety);
		requests.push(new Request(new URL(input, location.origin), init));

		return pages.shift() ?? Response.error();
	});

	return { requests };
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// Paging back must not replay withdrawn prose, or pass a post cursor to the directory.
it('rechecks each page by account-bound POST and never turns history into a link or saved place', async () => {
	await page.viewport(360, 780);
	const listPage = 'directory-cursor';
	const postPage = 'place-cursor';
	const missing = { kind: 'withheld', place: post.place };

	const { requests } = replies(
		Response.json({ ...directory, scenes: [], cursor: listPage }),
		Response.json(directory),
		Response.json({ ...thread, cursor: postPage }),
		Response.json({
			...thread,
			places: [{ ...post, body: 'Later tide', place: { epoch: 1, seq: 0 } }]
		}),
		Response.json({ ...directory, places: [missing], cursor: postPage }),
		Response.json({ ...directory, scenes: [] })
	);

	await render(LegacyHistory, scope);
	await browse.click();
	await next.click();
	await expect.element(select).toBeVisible();
	expect(requests).toHaveLength(2);
	await select.click();
	await expect.element(page.getByRole('heading', { name: title })).toHaveFocus();
	const article = page.getByRole('article');
	await expect.element(article).toHaveTextContent(body);
	expect(article.element().querySelector('a,img,button,input,textarea')).toBeNull();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);

	const outside = JSON.stringify([
		location.href,
		history.state,
		document.title,
		localStorage,
		sessionStorage
	]);

	for (const value of [actor, world, scene, title, listPage, postPage, 'The signal']) {
		expect(outside).not.toContain(value);
		expect(outside).not.toContain(encodeURIComponent(value));
	}

	await next.click();
	await expect.element(article).toHaveTextContent('Later tide');
	await page.getByRole('button', { name: 'Previous page' }).click();
	await expect.element(page.getByText('Post unavailable.')).toBeVisible();
	await expect.element(article).not.toBeInTheDocument();
	await userEvent.tab();
	await expect.element(page.getByRole('button', { name: 'Back to earlier scenes' })).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(page.getByText('No scenes to show on this page.')).toBeVisible();
	await expect.element(select).not.toBeInTheDocument();
	await page.getByRole('button', { name: 'Hide history' }).click();
	await expect.element(browse).toHaveFocus();

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.memberHistory`);
		expect(request.method).toBe('POST');
		expect(request.cache).toBe('no-store');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
	}

	expect(await Promise.all(requests.map((request) => request.json()))).toEqual([
		scope,
		{ ...scope, cursor: listPage },
		{ ...scope, scene },
		{ ...scope, scene, cursor: postPage },
		{ ...scope, scene },
		{ ...scope, cursor: listPage }
	]);
});

// A raw-word check alone misses phrases split by formatting. A safety update
// must close the reader, not fetch a new page in the background.
it('withholds filtered titles, bylines and formatted text and closes on safety changes', async () => {
	await page.viewport(1140, 800);

	const { requests } = replies(
		Response.json({
			...directory,
			scenes: [...directory.scenes, { scene: 'peaks', title: 'Deep snow' }]
		}),
		Response.json({
			...thread,
			places: [
				post,
				{ ...post, body: '*Deep* snow', place: { epoch: 0, seq: 3 } },
				{ ...post, author: other, body: 'A blocked account', place: { epoch: 0, seq: 4 } }
			]
		}),
		Response.json(directory)
	);

	await render(LegacyHistory, scope);
	await browse.click();
	await expect.element(select).toBeVisible();
	expect(document.body.textContent).not.toContain('Deep snow');
	await select.click();
	await expect.element(page.getByRole('article')).toHaveTextContent(body);
	expect(document.body.textContent).not.toMatch(/snow|blocked account|cccccc/);
	window.dispatchEvent(new Event('motet:safety-changed'));
	expect(document.body.textContent).not.toContain(title);
	expect(document.body.textContent).not.toContain(body);
	expect(requests).toHaveLength(2);
	await browse.click();
	await expect.element(select).toBeVisible();
	expect(await requests[2].json()).toEqual(scope);
});

// Two Worlds can share a scene key. A cached directory is not permission to read the new one.
it('drops the old page and checks the new World before requesting any titles', async () => {
	const { requests } = replies(Response.json(directory), Response.json(thread));
	const screen = await render(LegacyHistory, scope);
	await browse.click();
	await select.click();
	await expect.element(page.getByRole('article')).toHaveTextContent(body);
	await screen.rerender({ world: other });
	await expect.element(browse).toBeVisible();
	expect(document.body.textContent).not.toContain(title);
	expect(document.body.textContent).not.toContain(body);
	await browse.click();
	await expect.element(page.getByRole('alert')).toHaveTextContent(/safety settings/);
	await expect.element(browse).toHaveFocus();
	expect(requests).toHaveLength(2);
});

// A connectivity hint can be wrong in both directions. An offline event
// during a real read must still discard a late reply and the old directory.
it('accepts a live local directory and conceals the request if connectivity changes', async () => {
	vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
	const pending = Promise.withResolvers<Response>();
	const { requests } = replies(Response.json(directory), pending.promise, Response.error());
	await render(LegacyHistory, scope);
	await browse.click();
	await select.click();
	await expect.poll(() => requests.length).toBe(2);
	window.dispatchEvent(new Event('offline'));
	expect(requests[1].signal.aborted).toBe(true);
	pending.resolve(Response.json(thread));
	await expect.element(browse).toBeVisible();
	await browse.click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	expect(document.body.textContent).not.toContain(title);
	expect(document.body.textContent).not.toContain(body);
});

// Even the same verified account needs a new check after leaving the tab.
it.each(['visibilitychange', 'motet:changing-account', 'pagehide'])(
	'discards late history after %s and reports membership loss on the next read',
	async (event) => {
		const late = Promise.withResolvers<Response>();

		const { requests } = replies(
			Response.json(directory),
			late.promise,
			Response.json({ error: 'Forbidden', message: body }, { status: 403 })
		);

		const onDenied = vi.fn();
		await render(LegacyHistory, { ...scope, onDenied });
		await browse.click();
		await select.click();
		await expect.poll(() => requests.length).toBe(2);

		if (event === 'visibilitychange') {
			const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
			document.dispatchEvent(new Event(event));
			hidden.mockRestore();
			document.dispatchEvent(new Event(event));
		} else window.dispatchEvent(new Event(event));
		notifyAccounts([{ did: actor, handle: 'reader.example' }]);
		late.resolve(Response.json(thread));
		await expect.element(browse).toBeVisible();
		await expect.element(page.getByRole('article')).not.toBeInTheDocument();
		expect(requests).toHaveLength(2);
		await browse.click();
		await expect.element(page.getByRole('alert')).toBeVisible();
		expect(onDenied).toHaveBeenCalledOnce();
		expect(document.body.textContent).not.toContain(body);
	}
);

// A single malformed or mismatched place must not leave the first post visible.
it.each([
	{ actor: other },
	{ world: other },
	{ scenes: [{ scene: 'elsewhere', title }] },
	{ scenes: [{ scene, title, labels: ['hidden'] }] },
	{ places: [post, { kind: 'withheld', place: { epoch: 1, seq: 0 }, body: 'Do not display' }] }
])('rejects a mixed page without displaying partial prose: %#', async (changes) => {
	replies(Response.json(directory), Response.json({ ...thread, ...changes }));
	await render(LegacyHistory, scope);
	await browse.click();
	await select.click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	await expect.element(page.getByRole('article')).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain(title);
});
