import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { nextTid } from '#lib/tid.js';
import Writing from '../../routes/settings/Writing.svelte';
import MemberPostControls from './MemberPostControls.svelte';
import { storedPostAttempt, storePostAttempt } from './post.js';

const selection = '2a5a0225-6296-45f1-8c43-2af5f3519bde';
const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const other = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const original = 'd7a35390-ad8f-4124-8e4f-2ac0a972e055';
const decision = { status: 'admitted', epoch: 1, seq: 4 };
const receipt = { ...decision, published: true };

const memberRoles = [
	{ author: actor, id: '3lkpm73o53k42', name: 'Birch' },
	{ author: other, id: '3lkpm73o53k43', name: 'Maple' },
	{ author: actor, id: '3lkpm73o53k44', name: 'Ash' }
];

function replies(
	...reports: Array<
		| Response
		| { status: 'prepared' | 'writeUnconfirmed' | 'admissionUnconfirmed' }
		| (typeof decision & { published?: boolean | string })
	>
) {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(await request.json());

		const report = reports.shift();

		return report instanceof Response ? report : Response.json(report);
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
	storePostAttempt(actor, null);
	storePostAttempt(other, null);
});

// Losing the first receipt must not overwrite edits made on another device. Even
// after comparison, another change can win before the user confirms replacement.
it('keeps both drafts until a deliberate, revision-checked replacement or deletion', async () => {
	await page.viewport(390, 844);
	const remote = { id: selection, revision: original, body: 'From the other tab' };
	const newer = { id: selection, revision: crypto.randomUUID(), body: 'Another edit' };
	const body = '  🌘 *Moonrise*\n\n_West_  ';

	const requests = replies(
		Response.error(),
		Response.json(remote),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(newer),
		Response.json({ id: selection })
	);

	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const save = button('Save draft');
	await button('Full editor').click();
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await button('Add roll').click();
	await editor.fill(body);
	expect(requests).toEqual([]);
	await save.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(save).toBeDisabled();
	await button('Load draft').click();
	await expect.element(screen.getByText(remote.body)).toBeVisible();
	await expect.element(editor).toHaveValue(body);
	await button('Keep editor text').click();
	await save.click();
	await expect.element(button('Replace saved draft')).toBeVisible();
	expect(requests).toHaveLength(2);
	await button('Replace saved draft').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('changed');
	await expect.element(editor).toHaveValue(body);
	await expect.element(save).toBeDisabled();
	await button('Load draft').click();
	await expect.element(screen.getByText(newer.body)).toBeVisible();
	await button('Replace editor text').click();
	await expect.element(editor).toHaveValue(newer.body);
	await expect
		.element(screen.getByRole('combobox', { name: 'Posting as' }))
		.toHaveValue('out-of-character');
	await expect.element(button('Remove roll')).toBeVisible();
	await button('Delete saved draft').click();
	const panel = screen.getByRole('dialog').element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	expect(requests).toHaveLength(4);
	await button('Confirm deletion').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('deleted');
	await expect.element(editor).toHaveValue(newer.body);
	const get = { actor, id: selection, action: 'get' };
	const create = { actor, id: selection, action: 'save', body };
	expect(requests).toEqual([
		create,
		get,
		{ ...create, revision: remote.revision },
		get,
		{ actor, id: selection, action: 'delete', revision: newer.revision }
	]);
	const saved = JSON.stringify([localStorage, sessionStorage, history.state]);

	for (const value of ['Moonrise', newer.body, remote.body, newer.revision])
		expect(saved).not.toContain(value);
});

// A returning tab may get the same choice ID. Its old request must not fill a
// fresh editor, even if the transport ignores cancellation.
it('drops a hidden tab’s late draft and compares new edits made during a fresh load', async () => {
	const late = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => late.promise);
	const props = { actor, selection, protectedDraft: true };
	const screen = await render(MemberPostControls, props);
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const load = screen.getByRole('button', { name: 'Load draft' });
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	await load.click();
	await expect.element(post).toBeDisabled();
	await screen.rerender({ selection: null, pausedSelection: selection });
	await expect.element(load).not.toBeInTheDocument();
	await screen.rerender({ selection });
	const old = 'Earlier version';
	late.resolve(Response.json({ id: selection, body: old, revision: original }));
	const fresh = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => fresh.promise);
	await load.click();
	await expect.element(editor).toHaveValue('');
	const body = 'Writing while waiting';
	await editor.fill(body);
	await userEvent.keyboard('{Control>}{Enter}{/Control}');
	expect(storedPostAttempt(actor)).toBeNull();
	fresh.resolve(
		Response.json({ id: selection, body: 'Fresh text', revision: crypto.randomUUID() })
	);
	await expect.element(screen.getByText('Fresh text')).toBeVisible();
	await expect.element(editor).toHaveValue(body);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(screen.getByText('Fresh text')).not.toBeInTheDocument();
});

// Switching to history must not carry a previously fetched copy into view or
// silently replace the writer's later edits with the draft on another device.
it.each([false, true])(
	'keeps copy and delete available without changing paused edits (scene closed: %s)',
	async (closed) => {
		const remote = { id: selection, revision: original, body: 'From another device' };
		const newer = { id: selection, revision: crypto.randomUUID(), body: 'A later version' };

		const requests = replies(
			Response.json(remote),
			Response.json(remote),
			Response.json({ error: 'Conflict' }, { status: 409 }),
			Response.json(newer),
			Response.json({ id: selection })
		);

		const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		const editor = screen.getByRole('textbox', { name: 'Write a post' });
		const copy = screen.getByRole('textbox', { name: 'Saved draft text' });
		const paused = screen.getByRole('textbox', { name: 'Your draft text' });
		const text = 'Unpublished local edit';
		await button('Load draft').click();
		await expect.element(editor).toHaveValue(remote.body);
		await editor.fill(text);
		await screen.rerender({ archived: !closed, closed });
		await expect
			.element(screen.getByRole('group', { name: 'Protected draft' }))
			.toHaveTextContent(closed ? 'This scene is closed.' : 'This World is archived.');
		await expect.element(paused).toHaveValue(text);
		await expect.element(copy).not.toBeInTheDocument();
		await expect.element(button('Post')).not.toBeInTheDocument();
		await expect.element(button('Save draft')).not.toBeInTheDocument();
		const get = { actor, id: selection, action: 'get' };
		expect(requests).toEqual([get]);
		await button('Load draft').click();
		await expect.element(copy).toHaveValue(remote.body);
		await expect.element(copy).toHaveAttribute('readonly');
		await expect.element(paused).toHaveValue(text);
		await button('Delete saved draft').click();
		await button('Cancel').click();
		await expect.element(copy).toHaveValue(remote.body);
		expect(requests).toEqual([get, get]);
		await button('Delete saved draft').click();
		await button('Confirm deletion').click();
		await expect.element(screen.getByRole('alert')).toHaveTextContent('changed');
		await expect.element(copy).not.toBeInTheDocument();
		await button('Load draft').click();
		await expect.element(copy).toHaveValue(newer.body);
		await button('Delete saved draft').click();
		await button('Confirm deletion').click();
		await expect.element(screen.getByRole('status')).toHaveTextContent('deleted');
		await expect.element(copy).not.toBeInTheDocument();
		await screen.rerender({ archived: false, closed: false });
		await expect.element(editor).toHaveValue(text);
		const remove = { actor, id: selection, action: 'delete' };
		expect(requests).toEqual([
			get,
			get,
			{ ...remove, revision: original },
			get,
			{ ...remove, revision: newer.revision }
		]);
	}
);

// A fresh archived page has no editor. A denied recheck must not
// resurrect protected prose from a previous choice or a hidden tab.
it('shows a saved copy only on explicit load in the current archived scene', async () => {
	const next = crypto.randomUUID();
	const saved = { revision: original, body: 'An archived draft' };

	const requests = replies(
		Response.json({ id: selection, ...saved }),
		Response.json({ id: selection, ...saved }),
		Response.json({ id: next, ...saved }),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const onsenderror = vi.fn();

	const screen = await render(MemberPostControls, {
		actor,
		selection,
		protectedDraft: true,
		archived: true,
		onsenderror
	});

	const load = screen.getByRole('button', { name: 'Load draft' });
	const copy = screen.getByRole('textbox', { name: 'Saved draft text' });
	await expect.element(load).toBeVisible();
	expect(requests).toEqual([]);
	await load.click();
	await expect.element(copy).toHaveValue(saved.body);
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	await expect.element(copy).not.toBeInTheDocument();
	await load.click();
	await expect.element(copy).toHaveValue(saved.body);
	await screen.rerender({ selection: next });
	await expect.element(copy).not.toBeInTheDocument();
	await load.click();
	await expect.element(copy).toHaveValue(saved.body);
	await load.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(copy).not.toBeInTheDocument();
	expect(onsenderror).toHaveBeenCalledWith(next, 'NotFound', 404);
});

// Reads and draft actions share one refresh slot. Disabling the whole editor
// instead would interrupt writing or strand a check for an earlier submission.
it('holds draft actions and new posts during a read but accepts typing and checks the frozen send', async () => {
	const requests = replies(
		Response.json({ id: selection, revision: original }),
		{ status: 'writeUnconfirmed' },
		receipt
	);

	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('First version');
	await button('Save draft').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Draft saved');
	await screen.rerender({ readerBusy: true });

	for (const name of ['Load draft', 'Save draft', 'Delete saved draft', 'Post']) {
		await expect.element(button(name)).toBeDisabled();
	}

	await editor.fill('Updated while reading');
	await userEvent.keyboard('{Control>}{Enter}{/Control}');
	await expect.element(editor).toHaveValue('Updated while reading');
	expect(requests).toHaveLength(1);
	await screen.rerender({ readerBusy: false });
	await button('Post').click();
	await expect.element(button('Send the same draft again')).toBeVisible();
	await screen.rerender({ readerBusy: true });
	await button('Check post status').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests[1]).toMatchObject({ action: 'send', body: 'Updated while reading' });
	expect(requests[2]).toEqual({ action: 'status', attempt: storedPostAttempt(actor) });
});

// A changed account can reject both a send and a body-free status check. A
// normal scene denial would display the previous player's text for copying.
it.each(['send', 'status'])(
	'locks the account on a stale %s without dropping the request',
	async (action) => {
		if (action === 'status') storePostAttempt(actor, original);
		const lost = vi.fn();
		const onsenderror = vi.fn();
		const late = Promise.withResolvers<Response>();
		vi.stubGlobal('fetch', () => late.promise);
		const screen = await render(MemberPostControls, { actor, selection, onsenderror });

		if (action === 'send') await screen.getByRole('textbox').fill('Private text');
		await screen
			.getByRole('button', { name: action === 'send' ? 'Post' : 'Check post status', exact: true })
			.click();
		const id = storedPostAttempt(actor);
		expect(id).not.toBeNull();
		window.addEventListener('motet:stale-account', lost, { once: true });
		late.resolve(Response.json({ error: 'AuthRequired' }, { status: 401 }));
		await expect.poll(() => lost.mock.calls.length).toBe(1);
		expect(onsenderror).not.toHaveBeenCalled();
		expect(storedPostAttempt(actor)).toBe(id);
	}
);

// The saved version is personal, not the submission. Posting and retrying an edit
// must not delete that version, send its revision, or suppress the leave warning early.
it('guards changes after a protected save and retries the exact edited post without deleting the copy', async () => {
	const requests = replies(
		Response.json({ id: selection, revision: original }),
		{ status: 'prepared' },
		receipt
	);

	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const unload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
	await editor.fill('First version');
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Draft saved');
	expect(unload()).toBe(true);
	const body = '  _Second_ version  ';
	await editor.fill(body);
	expect(unload()).toBe(false);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('button', { name: 'Load draft' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');

	const send = {
		action: 'send',
		selection,
		body,
		register: 'in-character',
		attempt: storedPostAttempt(actor)
	};

	expect(requests).toEqual([
		{ action: 'save', actor, id: selection, body: 'First version' },
		send,
		send
	]);
});

// Only the selected IC role goes to the private API. A stale selection must not follow an OOC post.
it('offers only assigned roles, binds the chosen role to the attempt and omits it on OOC posts', async () => {
	const requests = replies({ status: 'prepared' }, receipt, receipt);

	const screen = await render(MemberPostControls, { actor, selection, memberRoles });
	const roles = screen.getByRole('combobox', { name: 'Character', exact: true });
	const editor = screen.getByRole('textbox');
	const submit = screen.getByRole('button', { name: 'Post', exact: true });

	expect(roles.element()).not.toHaveTextContent('Maple');
	await editor.fill('Among the trees');
	await submit.click();
	expect(requests).toEqual([]);
	await roles.selectOptions(memberRoles[2].id);
	await submit.click();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await screen.getByRole('button', { name: 'Write another post' }).click();
	expect(requests[0]).toMatchObject({
		memberCharacter: memberRoles[2].id,
		register: 'in-character'
	});
	expect(requests[1]).toEqual(requests[0]);
	await roles.selectOptions(memberRoles[0].id);
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await expect.element(roles).not.toBeInTheDocument();
	await editor.fill('A note');
	await submit.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests[2]).not.toHaveProperty('memberCharacter');
});

// A recast may remove the selector entirely. Returning from a hidden tab
// must not silently attribute the preserved text to a new speaker.
it.each([true, false])(
	'requires review before sending a recast draft (one remaining role: %s)',
	async (one) => {
		const requests = replies(receipt);
		const screen = await render(MemberPostControls, { actor, selection, memberRoles });
		const editor = screen.getByRole('textbox', { name: 'Write a post' });
		const body = 'My turn at the oars';
		await screen
			.getByRole('combobox', { name: 'Character', exact: true })
			.selectOptions(memberRoles[0].id);
		await editor.fill(body);
		await screen.rerender({ selection: null, pausedSelection: selection, memberRoles: undefined });
		await screen.rerender({
			selection,
			pausedSelection: undefined,
			memberRoles: one ? [memberRoles[2]] : []
		});
		await expect.element(editor).toHaveValue(body);
		await editor.click();
		await userEvent.keyboard('{Control>}{Enter}{/Control}');
		expect(requests).toEqual([]);
		await screen.getByRole('button', { name: 'Use current selection' }).click();
		await screen.getByRole('button', { name: 'Post', exact: true }).click();
		await expect.element(screen.getByRole('button', { name: 'Write another post' })).toBeVisible();
		expect(requests).toEqual([
			{
				action: 'send',
				attempt: storedPostAttempt(actor),
				selection,
				body,
				register: 'in-character',
				...(one && { memberCharacter: memberRoles[2].id })
			}
		]);
	}
);

// A public preview would send the draft off the page. A hidden full editor could
// leave prose in the DOM, or re-opening it could publish the display text instead.
it('previews locally on a phone, hides the whole editor and retries the original source', async () => {
	await page.viewport(390, 844);
	const settings = await render(Writing);
	await settings.getByRole('switch', { name: 'Show word count' }).click();
	await settings.unmount();
	const requests = replies({ status: 'prepared' }, receipt);
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const preview = screen.getByRole('region', { name: 'Post preview' });
	await screen.getByRole('button', { name: 'Full editor', exact: true }).click();
	const before = '🌘  ';
	const word = 'Midnight';
	const after = ' \n\n  _East_ by mid`night`  ';
	await editor.fill(before + word + after);
	const field = editor.element();

	if (!(field instanceof HTMLTextAreaElement)) throw new Error('No prose editor');
	field.setSelectionRange(before.length, before.length + word.length + 1);
	await userEvent.keyboard('{Control>}b{/Control}');
	const body = before + '*Midnight*' + after;
	await expect.element(editor).toHaveValue(body);
	await screen.getByRole('button', { name: 'Preview post' }).click();
	await expect.element(preview).toBeVisible();
	await expect.element(screen.getByText('4 words')).toBeVisible();
	const panel = screen.getByRole('dialog').element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	expect(preview.element().querySelector('strong')?.textContent).toBe(word);
	expect(preview.element().querySelector('pre')?.textContent).toBe(
		'🌘  Midnight \n\n  East by midnight  '
	);
	await screen.rerender({ selection: null, pausedSelection: selection });
	expect(screen.container.textContent).not.toContain(word);
	expect(screen.container.querySelector('textarea')).toBeNull();
	await screen.rerender({ selection });
	await expect.element(editor).toHaveValue(body);
	await expect.element(preview).not.toBeInTheDocument();
	expect(requests).toEqual([]);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toHaveLength(2);
	expect(requests[0]).toMatchObject({ action: 'send', body });
	expect(requests[1]).toEqual(requests[0]);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(word);
});

// Textarea selections count LF, even for a draft saved with CRLF on another device.
// Using those offsets on the saved text could drop the last letter of the quote.
it('quotes just the selected lines and preserves a restored draft’s line endings', async () => {
	const body = 'Start\r\nMoon\r\nrises\r\nEnd';

	const requests = replies(
		Response.json({ id: selection, revision: original, body }),
		Response.json({ id: selection, revision: crypto.randomUUID() }),
		receipt
	);

	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await button('Load draft').click();
	await expect.element(editor).toHaveValue('Start\nMoon\nrises\nEnd');
	await button('Save draft').click();
	await button('Replace saved draft').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Draft saved');
	expect(requests[1]).toMatchObject({ action: 'save', body });
	const field = editor.element();

	if (!(field instanceof HTMLTextAreaElement)) throw new Error('No prose editor');
	field.setSelectionRange('Start\n'.length, 'Start\nMoon\nrises'.length);
	await button('Quote selection').click();
	await expect.element(editor).toHaveValue('Start\n“Moon\nrises”\nEnd');
	await button('Post').click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests[2]).toMatchObject({ action: 'send', body: 'Start\r\n“Moon\r\nrises”\r\nEnd' });
});

// A character count would permit markup past the byte limit, leaving a previously
// sendable draft invalid or silently cutting off its last word.
it('keeps the full UTF-8 draft when there is no room for formatting', async () => {
	const requests = replies(receipt);
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox');
	const body = '🌘'.repeat(16_383) + 'Dawn';
	await editor.fill(body);
	await screen.getByRole('button', { name: 'Quote selection' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(editor).toHaveValue(body);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toHaveLength(1);
	expect(requests[0]).toMatchObject({ body });
});

// Browser insertion replaces the selection unless we move it first. A plain
// value assignment instead would make Undo discard earlier writing too.
it('prepends a private quote as one undoable edit without changing the selection, role or roll', async () => {
	await page.viewport(390, 844);
	const requests = replies(receipt);

	const screen = await render(MemberPostControls, {
		actor,
		selection,
		memberRoles,
		protectedDraft: true
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const body = '🌘 At *midnight*';
	const prefix = '“Last light 🌗…”\n\n';
	await screen
		.getByRole('combobox', { name: 'Character', exact: true })
		.selectOptions(memberRoles[2].id);
	await editor.fill(body);
	const field = editor.element();

	if (!(field instanceof HTMLTextAreaElement)) throw new Error('No prose editor');
	field.setSelectionRange(3, 5, 'backward');
	await screen.getByRole('button', { name: 'Add roll' }).click();
	expect(screen.component.canQuote()).toBe(true);
	screen.component.quote('  Last light 🌗\r\nAt the harbour');
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue(prefix + body);
	expect(field.value.slice(field.selectionStart, field.selectionEnd)).toBe('At');
	expect(field.selectionDirection).toBe('backward');
	await userEvent.keyboard('{Control>}z{/Control}');
	await expect.element(editor).toHaveValue(body);
	await userEvent.keyboard('{Control>}y{/Control}');
	await expect.element(editor).toHaveValue(prefix + body);
	expect(requests).toEqual([]);
	expect(
		JSON.stringify([localStorage, sessionStorage, history.state, location.href])
	).not.toContain('Last light');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted');
	expect(requests).toHaveLength(1);
	expect(requests[0]).toMatchObject({
		body: prefix + body,
		register: 'in-character',
		memberCharacter: memberRoles[2].id,
		roll: { count: 1, sides: 20, modifier: 0 }
	});
});

// A rendered code span can itself contain emphasis marks. Re-parsing those
// marks would misquote the speaker. Never cut a grapheme to fit an excerpt.
it('refuses misleading quotes and marks a whole-character excerpt without rewriting a restored draft', async () => {
	const body = 'Opening\r\n\r\nClosing';
	const requests = replies(Response.json({ id: selection, revision: original, body }), receipt);
	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await screen.getByRole('button', { name: 'Load draft' }).click();
	await expect.element(editor).toHaveValue('Opening\n\nClosing');
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	screen.component.quote('*literal*');
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(editor).toHaveValue('Opening\n\nClosing');
	const line = '🌊'.repeat(159);
	const prefix = `“${line}…”\n\n`;
	screen.component.quote(`${line}👩🏾‍🚀`);
	await expect.element(editor).toHaveValue(prefix + 'Opening\n\nClosing');
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('status')).toHaveTextContent('differs');
	await userEvent.keyboard('{Control>}z{/Control}');
	await expect.element(editor).toHaveValue('Opening\n\nClosing');
	expect(window.dispatchEvent(new Event('beforeunload', { cancelable: true }))).toBe(true);
	await userEvent.keyboard('{Control>}y{/Control}');
	await expect.element(editor).toHaveValue(prefix + 'Opening\n\nClosing');
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted');
	expect(requests[1]).toMatchObject({ body: prefix + body, register: 'out-of-character' });
});

// Counting UTF-16 units instead of bytes could make a sendable draft invalid.
it('refuses an overflowing quote without shortening either text and accepts an exact fit', async () => {
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox');
	const body = '🌘'.repeat(16_381);
	await editor.fill(body);
	screen.component.quote('🌊!');
	await expect.element(screen.getByRole('alert')).toHaveTextContent('room');
	await expect.element(editor).toHaveValue(body);
	screen.component.quote('🌊');
	await expect.element(editor).toHaveValue(`“🌊”\n\n${body}`);
});

// A delayed action can outlive the button that offered it. It must not
// cancel a replacement decision, edit a concealed draft or affect a retry.
it('rechecks draft, scene and account state before accepting a quote', async () => {
	const load = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => load.promise);
	const screen = await render(MemberPostControls, { actor, selection, protectedDraft: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const body = 'Do not replace';

	const staleQuote = () => {
		expect(screen.component.canQuote()).toBe(false);
		screen.component.quote('Expired');
	};

	await editor.fill(body);
	await screen.getByRole('button', { name: 'Load draft' }).click();
	staleQuote();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	load.resolve(Response.json({ id: selection, revision: original, body: 'Remote' }));
	const keep = screen.getByRole('button', { name: 'Keep editor text' });
	await expect.element(keep).toBeVisible();
	staleQuote();
	await keep.click();
	await screen.rerender({ readerBusy: true });
	staleQuote();
	await screen.rerender({ readerBusy: false, concealed: true });
	staleQuote();
	await screen.rerender({ concealed: false, actor: other });
	staleQuote();
	await screen.rerender({ actor, archived: true });
	staleQuote();
	await screen.rerender({ archived: false, selection: null, pausedSelection: selection });
	staleQuote();
	await screen.rerender({ selection, pausedSelection: undefined });
	await expect.element(editor).toHaveValue(body);
	expect(screen.component.canQuote()).toBe(true);
	const requests = replies({ status: 'prepared' }, receipt);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	const resend = screen.getByRole('button', { name: 'Send the same draft again' });
	await expect.element(resend).toBeVisible();
	staleQuote();
	await resend.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted');
	expect(requests[1]).toMatchObject({ body });
});

// A legacy affirmative decision must not look like publication, or expose a second send.
it('waits for a marked same-attempt report before offering a scene refresh', async () => {
	const requests = replies(decision, receipt);
	const onrefresh = vi.fn(async () => {});
	const screen = await render(MemberPostControls, { actor, selection, onrefresh });

	await screen.getByRole('textbox', { name: 'Write a post' }).fill('Not a persistent draft');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect
		.element(screen.getByRole('status'))
		.toHaveTextContent('Publication hasn’t been confirmed.');
	const attempt = storedPostAttempt(actor);

	expect(attempt).not.toBeNull();
	expect(screen.getByRole('button', { name: 'Refresh scene' }).elements()).toHaveLength(0);
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	expect(screen.getByRole('button', { name: 'Send the same draft again' }).elements()).toHaveLength(
		0
	);
	expect(requests).toEqual([
		{ action: 'send', attempt, selection, body: 'Not a persistent draft', register: 'in-character' }
	]);

	await screen.getByRole('button', { name: 'Check post status' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests.at(-1)).toEqual({ action: 'status', attempt });
	expect(requests).toHaveLength(2);
	expect(onrefresh).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Refresh scene' }).click();
	expect(onrefresh).toHaveBeenCalledOnce();
	expect(onrefresh).toHaveBeenCalledWith({ epoch: 1, seq: 4 });
});

// A new page knows only an opaque UUID and cannot restore a draft or send on its own.
it('reloads without work, then checks and retries only the original attempt without a draft', async () => {
	storePostAttempt(actor, original);
	const requests = replies({ ...decision, published: 'true' }, receipt);
	const onrefresh = vi.fn(async () => {});

	const screen = await render(MemberPostControls, {
		actor,
		selection,
		onrefresh,
		protectedDraft: true
	});

	const check = screen.getByRole('button', { name: 'Check post status' });

	await expect.element(check).toBeVisible();
	expect(requests).toEqual([]);
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	await check.click();
	await expect
		.element(screen.getByRole('status'))
		.toHaveTextContent('Publication hasn’t been confirmed.');
	await screen.getByRole('button', { name: 'Check publication' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toEqual([
		{ action: 'status', attempt: original },
		{ action: 'retry', attempt: original }
	]);
	expect(storedPostAttempt(actor)).toBe(original);
	await expect.element(screen.getByText(/To delete it, choose/)).not.toBeInTheDocument();
	expect(onrefresh).not.toHaveBeenCalled();
	expect(screen.getByRole('button', { name: 'Refresh scene' }).elements()).toHaveLength(0);
});

// An archive can block admission after the post was written. NotFound must
// not discard the attempt or prompt a replacement while its outcome is unknown.
it('checks the same private attempt after a denial without resending the draft', async () => {
	const requests = replies(Response.json({ error: 'NotFound' }, { status: 404 }), {
		status: 'admissionUnconfirmed'
	});

	const screen = await render(MemberPostControls, { actor, selection });
	await screen.getByRole('textbox').fill('Before archive');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Check post status');
	const attempt = storedPostAttempt(actor);
	expect(attempt).not.toBeNull();
	expect(requests).toHaveLength(1);
	expect(requests[0]).toMatchObject({ action: 'send', attempt, selection });
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	await screen.rerender({ selection: null });
	await screen.getByRole('button', { name: 'Check post status' }).click();
	await expect
		.element(screen.getByRole('button', { name: 'Check and retry admission' }))
		.toBeVisible();
	expect(screen.getByRole('alert').elements()).toHaveLength(0);
	expect(requests.slice(1)).toEqual([{ action: 'status', attempt }]);
});

// Only the original scene should close if rechecking a write reveals lost access.
it.each([false, true])(
	'reports a denied retry only to the same scene (restored: %s)',
	async (restored) => {
		const requests = replies(
			{ status: 'writeUnconfirmed' },
			Response.json({ error: 'ConsentRequired' }, { status: 403 })
		);

		const onsenderror = vi.fn();

		if (restored) storePostAttempt(actor, original);
		const screen = await render(MemberPostControls, { actor, selection, onsenderror });

		if (restored) await screen.getByRole('button', { name: 'Check post status' }).click();
		else {
			await screen.getByRole('textbox').fill('Hidden harbour');
			await screen.getByRole('button', { name: 'Post', exact: true }).click();
		}

		const attempt = storedPostAttempt(actor);
		await screen.getByRole('button', { name: 'Check and retry admission' }).click();
		await expect.element(screen.getByRole('alert')).toBeVisible();

		if (restored) expect(onsenderror).not.toHaveBeenCalled();
		else expect(onsenderror).toHaveBeenCalledWith(selection, 'ConsentRequired', 403);
		expect(requests[1]).toEqual({ action: 'retry', attempt });
		expect(storedPostAttempt(actor)).toBe(attempt);
	}
);

// A write may have reached the PDS just before the archive. Keep the receipt check,
// but don't offer to send that draft again or start a new one when it completes.
it.each([false, true])(
	'recovers an uncertain post without sending prose again (scene closed: %s)',
	async (closed) => {
		const uncertain = { status: 'writeUnconfirmed' } as const;
		const requests = replies(uncertain, uncertain, receipt);
		const screen = await render(MemberPostControls, { actor, selection });
		await screen.getByRole('textbox').fill('Before archive');
		await screen.getByRole('button', { name: 'Post', exact: true }).click();
		const resend = screen.getByRole('button', { name: 'Send the same draft again' });
		await expect.element(resend).toBeVisible();
		const attempt = storedPostAttempt(actor);
		await screen.rerender({ archived: !closed, closed });
		await expect.element(resend).not.toBeInTheDocument();
		expect(requests).toHaveLength(1);
		await screen.getByRole('button', { name: 'Check post status' }).click();
		await screen.getByRole('button', { name: 'Check and retry admission' }).click();
		await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
		await screen.getByRole('button', { name: 'Dismiss post result' }).click();
		await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
		expect(requests.slice(1)).toEqual([
			{ action: 'status', attempt },
			{ action: 'retry', attempt }
		]);
	}
);

// An account switch can revoke the session before navigation. Cancelling it
// must preserve unsaved text, and a confirmed change must not prompt again.
it('protects unsaved private prose through cancelled and completed account changes', async () => {
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const message = 'A private draft to keep';
	await editor.fill(message);
	vi.stubGlobal('confirm', () => false);

	const change = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(change()).toBe(false);
	await expect.element(editor).toHaveValue(message);
	vi.stubGlobal('confirm', () => true);
	expect(change()).toBe(true);
	window.dispatchEvent(new Event('motet:leaving-account'));
	expect(window.dispatchEvent(new Event('beforeunload', { cancelable: true }))).toBe(true);
	expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(message);
});

// Switching in the same tab must not let another player check or discard my pending post.
it('preserves the first player’s pending post when the second dismisses their own', async () => {
	storePostAttempt(actor, original);
	const requests = replies(decision, receipt);
	const screen = await render(MemberPostControls, { actor: other, selection });
	await expect.element(screen.getByRole('textbox')).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Check post status' }))
		.not.toBeInTheDocument();
	await screen.getByRole('textbox').fill('A different player’s post');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await screen.getByRole('button', { name: 'Forget this request' }).click();
	await screen.getByRole('button', { name: 'Stop checking' }).click();
	await screen.unmount();
	const first = await render(MemberPostControls, { actor, selection });
	await first.getByRole('button', { name: 'Check post status' }).click();
	await expect.element(first.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toHaveLength(2);
	expect(requests[1]).toEqual({ action: 'status', attempt: original });
});

const npc = {
	author: other,
	card: nextTid(),
	name: 'River guide',
	controller: actor,
	grant: nextTid(),
	revision: nextTid()
};

const prompt = {
	prompt: nextTid(),
	target: actor,
	roll: { count: 2, sides: 8, modifier: -3 }
};

const tools = {
	actor,
	id: selection,
	sceneCid: 'bafy-pier',
	revision: nextTid(),
	canAssign: false,
	canAsk: false,
	grants: [npc],
	prompts: [prompt]
};

const safety = {
	revision: 'v1',
	words: [],
	muted: [],
	blocked: [],
	content: 'warn',
	spoilers: 'warn'
};

// Neither pin can be written twice while the first write might have landed.
it.each(['Use NPC: River guide', 'Use roll: 2d8-3'])(
	'requires a body-free check before resending an uncertain post with %s',
	async (choice) => {
		const requests = replies(
			Response.json(tools),
			Response.json(safety),
			{ status: 'writeUnconfirmed' },
			{ status: 'prepared' },
			receipt
		);

		const screen = await render(MemberPostControls, { actor, selection });
		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		await screen.getByRole('textbox', { name: 'Write a post' }).fill('Across the river');
		await button('NPCs and roll requests').click();
		await button(choice).click();
		await button('Hide tools').click();
		await button('Post').click();
		const resend = button('Send the same draft again');
		await expect.element(button('Check and retry admission')).toBeEnabled();
		await expect.element(resend).not.toBeInTheDocument();
		const attempt = storedPostAttempt(actor);
		await button('Check and retry admission').click();
		await resend.click();
		await expect.element(button('Write another post')).toBeVisible();
		expect(requests.slice(3)).toEqual([{ action: 'retry', attempt }, requests[2]]);
	}
);

// A retry must send the chosen pins or no body at all. Falling back to a role,
// saving the NPC with the draft or sending the dice to a status check breaks that boundary.
it('sends one frozen private NPC and requested roll without saving either', async () => {
	const requests = replies(
		Response.json(tools),
		Response.json(safety),
		Response.json({ id: selection, revision: original }),
		{ status: 'prepared' },
		{ status: 'writeUnconfirmed' },
		{ status: 'admissionUnconfirmed' },
		receipt
	);

	const screen = await render(MemberPostControls, {
		actor,
		selection,
		memberRoles,
		protectedDraft: true
	});

	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const body = 'Under the old bridge';
	await screen.getByRole('textbox', { name: 'Write a post' }).fill(body);
	const role = screen.getByRole('combobox', { name: 'Character', exact: true });
	await role.selectOptions(memberRoles[0].id);
	expect(requests).toEqual([]);
	await button('NPCs and roll requests').click();
	await button('Use NPC: River guide').click();
	await button('Use roll: 2d8-3').click();
	await button('Hide tools').click();
	await expect.element(role).not.toBeInTheDocument();
	await expect.element(screen.getByText('NPC · River guide')).toBeVisible();
	await expect.element(screen.getByText('2d8-3', { exact: true })).toBeVisible();
	await button('Save draft').click();
	await button('Post').click();
	await button('Send the same draft again').click();
	await button('Check post status').click();
	await button('Check and retry admission').click();
	const stored = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

	for (const value of [body, selection, npc.name, npc.card, npc.grant, npc.revision, prompt.prompt])
		expect(stored).not.toContain(value);

	const attempt = storedPostAttempt(actor);
	await button('Write another post').click();
	await expect.element(role).toHaveValue('');
	await expect.element(button('Add roll')).toBeVisible();

	const send = {
		action: 'send',
		attempt,
		selection,
		body,
		register: 'in-character',
		npc,
		rollPrompt: prompt.prompt,
		roll: prompt.roll
	};

	expect(requests).toEqual([
		{ actor, id: selection, action: 'status' },
		{ actor, action: 'get' },
		{ actor, id: selection, action: 'save', body },
		send,
		send,
		{ action: 'status', attempt },
		{ action: 'retry', attempt }
	]);
});

// A scene recheck can return the same choice. Losing the NPC while keeping
// the prose must not quietly post it as the player's default character.
it('requires review after a pause instead of sending a stale private speaker or roll', async () => {
	const requests = replies(Response.json(tools), Response.json(safety), receipt);

	const screen = await render(MemberPostControls, {
		actor,
		selection,
		memberRoles: [memberRoles[0]]
	});

	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const body = 'The water rises';
	await editor.fill(body);
	await button('NPCs and roll requests').click();
	await button('Use NPC: River guide').click();
	await button('Use roll: 2d8-3').click();
	await screen.rerender({ selection: null, pausedSelection: selection });
	expect(screen.container.textContent).not.toContain(npc.name);
	await screen.rerender({ selection, pausedSelection: undefined });
	await expect.element(editor).toHaveValue(body);
	await expect.element(button('Post')).toBeDisabled();
	await editor.click();
	await userEvent.keyboard('{Control>}{Enter}{/Control}');
	expect(storedPostAttempt(actor)).toBeNull();
	await button('Use current selection').click();
	await button('Post').click();
	await expect.element(button('Write another post')).toBeVisible();
	expect(requests.at(-1)).toEqual({
		action: 'send',
		attempt: storedPostAttempt(actor),
		selection,
		body,
		register: 'in-character',
		memberCharacter: memberRoles[0].id
	});
});

// Confusing a reading choice with posting consent would expose a live editor
// to the GM or carry the GM's earlier status into a fresh posting session.
it('lets a private reader manage requests without enabling posting', async () => {
	const requests = replies(
		Response.json({ ...tools, canAsk: true, players: [actor] }),
		Response.json(safety)
	);

	const screen = await render(MemberPostControls, {
		actor,
		selection: null,
		readSelection: selection
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const player = screen.getByRole('combobox', { name: 'Cast player' });
	expect(requests).toEqual([]);
	await screen.getByRole('button', { name: 'NPCs and roll requests' }).click();
	await player.selectOptions(actor);
	await expect.element(screen.getByRole('button', { name: 'Cancel request' })).toBeVisible();
	await expect.element(editor).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: /Use roll/ })).not.toBeInTheDocument();
	await screen.rerender({ selection: crypto.randomUUID(), readSelection: undefined });
	await expect.element(player).not.toBeInTheDocument();
	await expect.element(editor).toBeVisible();
	expect(requests).toEqual([
		{ actor, id: selection, action: 'status' },
		{ actor, action: 'get' }
	]);
});

// A private retry must not re-open the dice picker or issue a second attempt.
it('requires prose, resends the frozen roll and starts the next post without dice', async () => {
	const requests = replies({ status: 'prepared' }, receipt);
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	const add = screen.getByRole('button', { name: 'Add roll' });
	await add.click();
	await editor.fill('   ');
	await post.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Write something');
	expect(requests).toEqual([]);
	await editor.fill('A narrow passage');
	await screen.getByRole('combobox', { name: 'Die size' }).selectOptions('other');
	await screen.getByRole('spinbutton', { name: 'Sides' }).fill('37');
	await post.click();
	await expect.element(screen.getByRole('button', { name: 'Remove roll' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await screen.getByRole('button', { name: 'Write another post' }).click();
	await expect.element(add).toBeVisible();
	expect(requests).toHaveLength(2);
	expect(requests[0]).toMatchObject({
		action: 'send',
		selection,
		roll: { count: 1, sides: 37, modifier: 0 }
	});
	expect(requests[1]).toEqual(requests[0]);
});
