import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Editor from './Editor.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const options = { world, actor, oncancel: vi.fn() };
const root = `/w/${encodeURIComponent(world)}/lore?page=`;

const current = {
	page: '3mbw7n5hz2222',
	cid: 'current',
	title: 'The trail',
	updatedAt: '2026-02-04T08:13:00Z',
	links: [],
	matches: true,
	stub: false
};

const peak = { ...current, page: '3mbw7n5hz2223', title: 'Summit' };
const path = { ...current, page: '3mbw7n5hz2224', title: 'Old road' };
const bridge = { ...current, page: '3mbw7n5hz2225', title: 'Bridge' };
const published = { canEdit: true, page: current.page, cid: 'saved' };

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A picker that reads the selection after focus moves can erase prose, use the
// result title instead of the author's words, or submit on the picker Enter.
it('keeps selection, authored labels and facts through keyboard insertion and preview', async () => {
	await page.viewport(390, 844);
	const requests = replies(Response.json(published));
	const duplicate = { ...bridge, title: peak.title };
	const pages = [duplicate, peak, path];
	const screen = await render(Editor, { ...options, pages, mode: 'create', parent: peak.page });
	const parent = screen.getByRole('combobox', { name: 'Parent page' });
	await expect.element(parent).toHaveValue(peak.page);
	await expect
		.element(parent.getByRole('option', { name: new RegExp(duplicate.page) }))
		.toBeInTheDocument();
	await screen.getByRole('searchbox', { name: 'Filter parent page' }).fill('Old');
	await expect.element(parent).toHaveValue(peak.page);
	await screen.getByRole('textbox', { name: 'Title' }).fill(current.title);
	await screen.getByRole('button', { name: 'Add fact' }).click();
	await screen.getByRole('textbox', { name: 'Fact 1 name' }).fill('Length');
	await screen.getByRole('textbox', { name: 'Fact 1 value' }).fill('5 miles');
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill('Walk east at dawn.');
	const editor = text.element();

	if (!(editor instanceof HTMLTextAreaElement)) throw new Error('Expected editable page text');
	editor.setSelectionRange(5, 9);
	await screen.getByRole('button', { name: 'Insert link' }).click();
	await screen.getByRole('combobox', { name: 'Search lore' }).fill('Old road');
	await userEvent.keyboard('{Enter}');
	await expect.element(text).toHaveFocus();
	editor.setSelectionRange(0, 4);
	await screen.getByRole('button', { name: 'Bold' }).click();
	await screen.getByRole('button', { name: 'Preview' }).click();
	const preview = screen.getByRole('region', { name: 'Page preview' });
	await expect
		.element(preview.getByRole('link', { name: 'east' }))
		.toHaveAttribute('href', root + path.page);
	await expect.element(preview.getByText('5 miles')).toBeVisible();
	await screen.getByRole('button', { name: 'Back to editing' }).click();
	await expect.element(text).toHaveFocus();
	expect(editor.value.slice(editor.selectionStart, editor.selectionEnd)).toBe('Walk');
	expect(requests).toHaveLength(0);
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests[0]).toMatchObject({
		content: {
			parent: peak.page,
			body: `*Walk* [east](${root}${path.page}) at dawn.`,
			links: [path.page]
		}
	});
});

// Automatically listing every source link would give away hidden destinations.
// Dropping prior links wholesale would also unlink a manually related page.
it('keeps manual links and visible current references, not spoilers, code, self or other Worlds', async () => {
	const requests = replies(Response.json(published));
	const hidden = `[hidden](${root}${peak.page})`;
	const entry = { ...current, info: [], body: hidden, links: [bridge.page, peak.page] };
	const pages = [entry, peak, path, bridge];
	const screen = await render(Editor, { ...options, pages, mode: 'save', entry });

	const body = [
		`[self](${root}${entry.page})`,
		`[abroad](/w/${encodeURIComponent(actor)}/lore?page=${peak.page})`,
		'`' + hidden + '`',
		`[road](${root}${path.page})`,
		`- [again](${root}${path.page}#article)`,
		':::spoiler',
		hidden
	].join('\n');

	await screen.getByRole('textbox', { name: 'Page text' }).fill(body);
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests[0]).toMatchObject({ content: { body, links: [bridge.page, path.page] } });
});

// Silently truncating related pages would break deletion checks. Recomputing a
// retry against a newer tree could shift the swap target or change the operation.
it('preserves an overfull draft and freezes the exact accepted request across a refresh', async () => {
	const requests = replies(Response.error(), Response.json(published));
	const entry = { ...current, info: [], body: '' };

	const targets = Array.from('abcdefghijklmnopq', (suffix) => ({
		...peak,
		page: `3mbw7n5hz222${suffix}`
	}));

	const screen = await render(Editor, {
		...options,
		pages: [entry, ...targets],
		mode: 'save',
		entry
	});

	const text = screen.getByRole('textbox', { name: 'Page text' });
	const publish = screen.getByRole('button', { name: 'Publish publicly' });
	const links = targets.map((target) => `[route](${root}${target.page})`);
	await text.fill(links.join('\n'));
	await publish.click();
	await expect.element(text).toHaveValue(links.join('\n'));
	await text.fill(`[gone](${root}${path.page})`);
	await publish.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('unavailable');
	expect(requests).toHaveLength(0);
	await text.fill(links.slice(1).join('\n'));
	await publish.click();
	const retry = screen.getByRole('button', { name: 'Retry publication' });
	await expect.element(retry).toBeVisible();
	await screen.rerender({ actor: world, pages: [{ ...entry, cid: 'newer' }] });
	await expect.element(retry).toBeDisabled();
	await screen.rerender({ actor });
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests[0]).toMatchObject({
		actor,
		swapRecord: entry.cid,
		content: { links: targets.slice(1).map((target) => target.page) }
	});
	expect(requests[1]).toEqual(requests[0]);
});

// The tenor may have created the page before the AppView withheld its receipt.
// A new operation after the author returns would create a second page.
it('retries the same creation after a withheld receipt without discarding the draft', async () => {
	const requests = replies(
		Response.json({ error: 'UpstreamFailure' }, { status: 502 }),
		Response.json(published)
	);

	const screen = await render(Editor, {
		...options,
		mode: 'create',
		pages: [peak],
		parent: peak.page
	});

	const title = screen.getByRole('textbox', { name: 'Title' });
	const text = screen.getByRole('textbox', { name: 'Page text' });
	const unload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
	const body = 'Follow the cairns.';
	await title.fill(current.title);
	await text.fill(body);
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	const retry = screen.getByRole('button', { name: 'Retry publication' });
	await expect.element(retry).toBeEnabled();
	await expect.element(title).toBeDisabled();
	await expect.element(text).toBeDisabled();
	expect(unload()).toBe(false);
	await screen.rerender({ actor: world });
	await expect.element(retry).toBeDisabled();
	await screen.rerender({ actor, pages: [peak, current] });
	await expect.element(text).toHaveValue(body);
	expect(requests).toHaveLength(1);
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(unload()).toBe(true);
	expect(requests[0]).toMatchObject({
		action: 'create',
		actor,
		world,
		op: expect.any(String),
		content: { title: current.title, body, parent: peak.page }
	});
	expect(requests).toEqual([requests[0], requests[0]]);
});

// A fresh page can replace the editor's source or drop one of its links. A blocked clipboard
// must not force a writer to lose that draft just to review the current revision.
it('offers the complete draft and a separate latest page after a conflict', async () => {
	if (navigator.clipboard)
		vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error());
	const requests = replies(Response.json({ error: 'Conflict' }, { status: 409 }));

	const entry = {
		...current,
		body: 'Earlier',
		info: [{ label: 'Length', value: '5 miles' }],
		parent: peak.page,
		links: [bridge.page]
	};

	const screen = await render(Editor, {
		...options,
		pages: [entry, peak, bridge],
		mode: 'save',
		entry
	});

	const body = '  *East* at dawn.\n\nKeep going.';
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill(body);
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	const latest = screen.getByRole('link', { name: /Open latest page/ });
	await expect.element(latest).toHaveAttribute('href', `${root}${entry.page}#article`);
	await expect.element(latest).toHaveAttribute('target', '_blank');
	await screen.rerender({ pages: [{ ...entry, cid: 'newer' }, peak] });
	await screen.getByRole('button', { name: 'Copy draft' }).click();
	const copy = screen.getByRole('textbox', { name: 'Copy this draft' });
	await expect.element(copy).toBeVisible();
	const field = copy.element();

	if (!(field instanceof HTMLTextAreaElement)) throw new Error('Expected a selectable draft');

	for (const part of [
		root + entry.page,
		entry.title,
		peak.title,
		'Length: 5 miles',
		bridge.page,
		body
	])
		expect(field.value).toContain(part);
	await expect.element(text).toHaveValue(body);
	await expect.element(text).toBeEnabled();
	expect(requests).toHaveLength(1);
});

// A refusal after a lost reply doesn't settle the first write. Recovery must not authorize a
// second account to copy or retry the draft, or change the request on switching back.
it('preserves the unknown operation across a conflicting retry and an account change', async () => {
	const requests = replies(
		Response.error(),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(published)
	);

	const entry = { ...current, info: [], body: '' };
	const screen = await render(Editor, { ...options, mode: 'save', entry, pages: [entry] });
	const text = screen.getByRole('textbox', { name: 'Page text' });
	await text.fill('Do not lose this edit.');
	await screen.getByRole('button', { name: 'Publish publicly' }).click();
	const retry = screen.getByRole('button', { name: 'Retry publication' });
	await retry.click();
	const copy = screen.getByRole('button', { name: 'Copy draft' });
	await expect.element(copy).toBeEnabled();
	await expect.element(text).toBeDisabled();
	await screen.rerender({ actor: world, pages: [{ ...entry, cid: 'newer' }] });
	await expect.element(copy).not.toBeInTheDocument();
	await expect.element(retry).toBeDisabled();
	await screen.rerender({ actor });
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Page published.');
	expect(requests).toEqual([requests[0], requests[0], requests[0]]);
});
