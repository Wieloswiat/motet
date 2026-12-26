import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Library from './Library.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const pageId = '3mbw7n5hz2222';

const latest = {
	page: pageId,
	cid: 'latest',
	title: 'The mountain',
	updatedAt: '2026-02-04T08:13:00Z',
	links: [],
	matches: true,
	stub: false
};

const places = { ...latest, title: 'Places', page: '3mbw7n5hz2223', stub: true };
const guide = { ...latest, title: 'Climbing guide', page: '3mbw7n5hz2224', links: [pageId] };
const prior = { ...latest, title: 'First summit', cid: 'old', updatedAt: '2026-01-03T08:13:00Z' };

const current = {
	...latest,
	parent: places.page,
	info: [{ label: 'Height', value: '40m' }],
	body: `Wind and snow.
## Routes
|Trail|Length|
|West|5 km|
:::spoiler Warning
## A trap
<a href="/">Inert</a>`
};

const lore = { pages: [current, places, guide], current, history: [latest, prior] };

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A spoiler heading copied into the contents or rendered as markup exposes it before consent.
it('keeps spoiler text out of the contents and inert on reveal, including unfinished spoilers', async () => {
	await page.viewport(1180, 800);
	const screen = await render(Library, { world, lore, create: false });
	const toc = screen.getByRole('navigation', { name: 'On this page' });
	await expect.element(toc.getByRole('link', { name: 'Routes' })).toBeVisible();
	await expect.element(toc.getByText('A trap')).not.toBeInTheDocument();
	await expect.element(screen.getByText('A trap')).not.toBeVisible();
	await expect.element(screen.getByRole('cell', { name: 'West' })).toBeVisible();
	await expect
		.element(screen.getByRole('article').getByRole('link', { name: guide.title, exact: true }))
		.toHaveAttribute('href', `/w/${encodeURIComponent(world)}/lore?page=${guide.page}#article`);
	await screen.getByText('Warning').click();
	await expect.element(screen.getByText('A trap')).toBeVisible();
	await expect.element(screen.getByRole('link', { name: 'Inert' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'History' }).click();
	await expect
		.element(screen.getByRole('link', { name: /First summit/ }))
		.toHaveAttribute(
			'href',
			`/w/${encodeURIComponent(world)}/lore?page=${pageId}&version=old#article`
		);
});

// Traversal after a collapse must not strand keyboard readers on a hidden child.
it('returns to the selected page’s parent and can reopen it from the keyboard', async () => {
	await page.viewport(1180, 800);
	const screen = await render(Library, { world, lore, create: false });
	const child = screen.getByRole('treeitem', { name: 'The mountain' });
	const parent = screen.getByRole('treeitem', { name: /Places/ });
	await screen.getByRole('searchbox').click();
	await userEvent.tab();
	await expect.element(child).toHaveFocus();
	await userEvent.keyboard('{ArrowLeft}{ArrowLeft}');
	await expect.element(parent).toHaveFocus();
	await expect.element(child).not.toBeInTheDocument();
	await userEvent.keyboard('{ArrowRight}{ArrowRight}');
	await expect.element(child).toHaveFocus();
});

// Restoring the old CID as the swap target would overwrite or conflict with newer work.
// A new operation on retry could publish the proposal twice after a lost response.
it('restores from history against the current revision and retries only the confirmed input', async () => {
	await page.viewport(390, 844);

	const requests = replies(
		Response.json({ canEdit: true }),
		Response.error(),
		Response.json({ canEdit: true, page: pageId, cid: 'published' })
	);

	const screen = await render(Library, {
		world,
		actor,
		lore: { ...lore, current: { ...current, ...prior } },
		create: false
	});

	await screen.getByRole('button', { name: 'Restore revision' }).click();
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill('  Wind and snow.');
	await screen.getByRole('textbox', { name: 'Fact 1 name' }).fill(' Height ');
	await screen.getByRole('textbox', { name: 'Fact 1 value' }).fill(' 40m ');
	await screen.getByRole('button', { name: 'Preview' }).click();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Restore publicly' }).click();
	await expect.element(text).toHaveValue('  Wind and snow.');
	await screen.getByRole('button', { name: 'Retry publication' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests[1]).toMatchObject({
		actor,
		world,
		page: pageId,
		swapRecord: latest.cid,
		op: expect.any(String),
		action: 'save',
		content: { title: prior.title, body: '  Wind and snow.', info: current.info }
	});
	expect(requests[2]).toEqual(requests[1]);
});

// A suggestion must never become a World write if a permission recheck later succeeds.
it('keeps a reader proposal local even when edit access returns', async () => {
	const requests = replies(Response.error(), Response.json({ canEdit: true }));
	const screen = await render(Library, { world, actor, lore, create: false });
	await screen.getByRole('button', { name: 'Suggest an edit' }).click();
	await screen.getByRole('textbox', { name: 'Page text' }).fill('My suggestion');
	await screen.getByRole('button', { name: 'Retry' }).click();
	await expect.element(screen.getByRole('link', { name: 'New page' })).toBeVisible();
	await screen.getByRole('button', { name: 'Copy suggestion' }).click();
	expect(requests).toHaveLength(2);
});

// Filtering to matches alone makes identically named leaves indistinguishable.
// A link from another article can also select a child of a collapsed parent.
it('keeps search matches under their parents and reopens the selected branch', async () => {
	await page.viewport(1180, 800);
	const context = { ...places, matches: false };
	const other = { ...guide, body: 'Snow trail', info: [] };
	const pages = [current, context, other];

	const screen = await render(Library, {
		world,
		lore: { pages, current: other, history: [] },
		create: false,
		q: 'snow'
	});

	const parent = screen.getByRole('treeitem', { name: /Places/ });
	const child = parent.getByRole('treeitem', { name: current.title });
	await expect.element(child).toBeVisible();
	await parent.getByRole('button', { name: 'Collapse Places' }).click();
	await expect.element(child).not.toBeInTheDocument();
	await screen.rerender({ lore: { pages, current, history: [] } });
	await expect.element(child).toBeVisible();
	await screen.getByRole('searchbox').click();
	await userEvent.tab();
	await userEvent.tab();
	await expect.element(child).toHaveFocus();
});

// A stub still organizes its own subpages. An incoming link or a grandchild isn't a direct child.
it('keeps subpages and both link directions navigable without opening the whole tree on a phone', async () => {
	await page.viewport(390, 844);
	replies(Response.json({ canEdit: true }));
	const stub = { ...places, links: [guide.page], body: '', info: [] };

	const summit = {
		...latest,
		title: 'Summit',
		page: '3mbw7n5hz2225',
		parent: current.page,
		links: [places.page]
	};

	const pages = [stub, current, guide, summit];

	const screen = await render(Library, {
		world,
		actor,
		create: false,
		lore: { current: stub, pages, history: [] }
	});

	const tree = screen.getByRole('tree', { includeHidden: true });
	await expect.element(tree).not.toBeVisible();
	const children = screen.getByRole('region', { name: 'Subpages' });
	await expect.element(children.getByRole('link')).toHaveAccessibleName(current.title);
	await expect
		.element(screen.getByRole('region', { name: 'Related pages' }).getByRole('link'))
		.toHaveAccessibleName(guide.title);
	await expect
		.element(screen.getByRole('region', { name: 'Mentioned in' }).getByRole('link'))
		.toHaveAccessibleName(summit.title);
	await expect
		.element(screen.getByRole('link', { name: 'New subpage' }))
		.toHaveAttribute(
			'href',
			`/w/${encodeURIComponent(world)}/lore?new&parent=${places.page}#article`
		);
	await screen.getByRole('button', { name: 'Browse pages' }).click();
	await expect.element(tree.getByRole('treeitem', { name: summit.title })).toBeVisible();
	await screen.rerender({ create: true, parent: places.page });
	await expect
		.element(screen.getByRole('combobox', { name: 'Parent page' }))
		.toHaveValue(places.page);
});

// A browser URL can contain search terms or point to a different line after an edit.
it('shares a clean page and pins a historical section to the displayed revision, not the latest', async () => {
	if (navigator.clipboard)
		vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error());

	const cid = 'bafyrei' + 'a'.repeat(52);
	const older = { ...current, ...prior, cid };

	const screen = await render(Library, {
		world,
		lore: { ...lore, current: older },
		q: 'snow',
		create: false
	});

	const url = `${location.origin}/w/${encodeURIComponent(world)}/lore?page=${pageId}`;
	await screen.getByRole('button', { name: 'Share' }).click();
	const field = screen.getByRole('textbox', { name: 'Copy this link' });
	await screen.getByRole('button', { name: 'Copy page link' }).click();
	await expect.element(field).toHaveValue(`${url}#article`);
	await screen.getByRole('button', { name: 'Copy revision link' }).click();
	await expect.element(field).toHaveValue(`${url}&version=${cid}#article`);
	await screen.getByRole('button', { name: 'Copy section link: Routes' }).click();
	await expect
		.element(screen.getByRole('textbox', { name: 'Section link' }))
		.toHaveValue(`${url}&version=${cid}#section-2`);
});

// Keying by observed CID drops a live draft. Rebinding the swap record silently overwrites another edit.
it('retains the original draft and exact retry if a newer revision arrives while editing', async () => {
	const requests = replies(
		Response.json({ canEdit: true }),
		Response.error(),
		Response.json({ canEdit: true, page: pageId, cid: 'published' })
	);

	const screen = await render(Library, { world, actor, lore, create: false });
	await screen.getByRole('button', { name: 'Edit page' }).click();
	const body = screen.getByRole('textbox', { name: 'Page text' });
	await body.fill('My unpublished route');

	const incoming = { ...current, cid: 'newer', body: 'Another route' };
	await screen.rerender({ lore: { ...lore, current: incoming, pages: [incoming, places, guide] } });
	await expect.element(body).toHaveValue('My unpublished route');
	await expect
		.element(screen.getByRole('link', { name: /Read latest/ }))
		.toHaveAttribute('href', `/w/${encodeURIComponent(world)}/lore?page=${pageId}#article`);
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	const retry = screen.getByRole('button', { name: 'Retry publication' });
	await expect.element(retry).toBeVisible();
	await screen.rerender({ lore });
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests[1]).toMatchObject({
		actor,
		world,
		swapRecord: current.cid,
		page: pageId,
		content: { body: 'My unpublished route' }
	});
	expect(requests[2]).toEqual(requests[1]);
});
