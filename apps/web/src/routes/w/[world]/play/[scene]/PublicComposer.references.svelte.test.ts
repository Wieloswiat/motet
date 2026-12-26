import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import type { at_motet_pilot_createpost as posts } from '@motet/lexicons';
import '../../../../../app.css';
import Writing from '../../../../settings/Writing.svelte';
import PublicComposer from './PublicComposer.svelte';
import { readDraft } from './public-draft.js';

const destination = { author: 'did:web:alice.test', world: 'did:web:harbour.test', scene: 'pier' };
const bob = 'did:web:bob.test';
const profilePath = '/profile/did%3Aweb%3Abob.test';

async function compose() {
	const requests: string[] = [];
	const posted: posts.CreatePostInput[] = [];
	vi.stubGlobal('fetch', async (input: string, init?: RequestInit) => {
		requests.push(input + (init?.body ?? ''));
		const url = new URL(input, location.origin);

		if (url.pathname.endsWith('.search'))
			return Response.json({
				hits: [
					{
						author: bob,
						authorHandle: 'bob.test',
						title: 'Bob',
						uri: `at://${bob}/at.motet.pilot.profile/self`
					}
				]
			});

		if (url.pathname.endsWith('.getPublicProfile'))
			return Response.json({
				profile: { author: bob, displayName: 'Bob', cid: 'v1' },
				handle: 'bob.test',
				characters: []
			});

		if (url.pathname.endsWith('.getSession')) return Response.json({ did: destination.author });

		return Response.error();
	});

	const screen = await render(PublicComposer, {
		...destination,
		closed: false,
		blocked: false,
		onpost: async (post: posts.CreatePostInput) => {
			posted.push(post);
		}
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const element = editor.element();

	if (!(element instanceof HTMLTextAreaElement)) throw new Error('No prose editor');
	const search = screen.getByRole('combobox', { name: 'Search players' });
	const mention = screen.getByRole('button', { name: 'Mention a player or character' });

	async function chooseBob() {
		await expect.element(search).toHaveValue('');
		await search.fill('bob');
		await expect.element(screen.getByRole('option', { name: /@bob.test/ })).toBeVisible();
		await userEvent.keyboard('{Enter}');
		await expect.element(editor).toHaveFocus();
	}

	return { screen, editor, element, mention, search, chooseBob, requests, posted };
}

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
});

// A lookup seeded with the selection would leak the draft. The display label, not a handle or
// destination path, is part of the prose. Neither preview nor Enter in search may publish it.
it('links a local selection without sending it to search and retries the exact saved source', async () => {
	await page.viewport(390, 844);
	const settings = await render(Writing);
	await settings.getByRole('switch', { name: 'Show word count' }).click();
	await settings.unmount();
	const { screen, editor, element, mention, chooseBob, requests, posted } = await compose();
	const label = 'secret pilot';
	const before = '🌘 *Ask* ';
	await editor.fill(`${before}${label}.`);
	element.setSelectionRange(before.length, before.length + label.length);
	await mention.click();
	await chooseBob();
	const body = `${before}[${label}](${profilePath}).`;
	await expect.element(editor).toHaveValue(body);
	expect(element.selectionStart).toBe(body.length - 1);
	await expect.element(screen.getByText('3 words')).toBeVisible();
	await screen.getByRole('button', { name: 'Preview post' }).click();
	await expect
		.element(screen.getByRole('link', { name: label }))
		.toHaveAttribute('href', profilePath);
	expect(requests.join(' ')).not.toMatch(/secret|previewPost/);
	expect(posted).toEqual([]);
	expect(readDraft(destination)).toBeNull();
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.poll(() => readDraft(destination)?.draft.body).toBe(body);
	const submit = screen.getByRole('button', { name: 'Post', exact: true });
	await submit.click();
	await submit.click();
	const saved = readDraft(destination)?.draft;
	await expect
		.poll(() => posted)
		.toEqual([
			{ ...destination, ...saved },
			{ ...destination, ...saved }
		]);
});

// Capturing ordinary @ input would interrupt prose or IME composition. Cancelling search
// must keep the original insertion point, including in the expanded editor.
it('waits for the keyboard shortcut and consumes only the standalone @ on a confirmed pick', async () => {
	const { screen, editor, element, search, chooseBob, requests } = await compose();
	await screen.getByRole('button', { name: 'Full editor', exact: true }).click();
	const text = 'Reach me@work or @ now';
	await editor.fill(text);
	const caret = text.lastIndexOf('@') + 1;
	element.setSelectionRange(caret, caret);
	element.dispatchEvent(
		new KeyboardEvent('keydown', { bubbles: true, ctrlKey: true, key: 'k', isComposing: true })
	);
	await expect.element(search).not.toBeInTheDocument();
	await userEvent.keyboard('{Control>}k{/Control}');
	await expect.element(search).toHaveFocus();
	await userEvent.keyboard('{Escape}');
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue(text);
	expect(element.selectionStart).toBe(caret);
	expect(requests).toEqual([]);
	await userEvent.keyboard('{Control>}k{/Control}');
	await chooseBob();
	await expect.element(editor).toHaveValue(`Reach me@work or [@bob.test](${profilePath}) now`);
});

// An inactive mention could consume the trigger in code or break a link already in the draft.
it('keeps the original source and selection when a mention would not render', async () => {
	const { editor, element, mention, chooseBob, screen } = await compose();
	const body = '[Hearth](/profile/did%3Aweb%3Aalice.test) and `try @ here`';
	await editor.fill(body);
	const caret = body.indexOf('@') + 1;

	for (const [start, end] of [
		[1, 7],
		[caret, caret]
	]) {
		element.setSelectionRange(start, end);
		await mention.click();
		await chooseBob();
		await expect.element(screen.getByText(/outside brackets/)).toBeVisible();
		await expect.element(editor).toHaveValue(body);
		expect(element.selectionStart).toBe(start);
		expect(element.selectionEnd).toBe(end);
	}
});

// UTF-16 lengths alone would let a short link push a multibyte post past the wire limit.
it('refuses an oversized mention without truncating the draft', async () => {
	const { editor, mention, chooseBob, screen } = await compose();
	const body = '🫖'.repeat(16383);
	await editor.fill(body);
	await mention.click();
	await chooseBob();
	await expect.element(screen.getByText(/Not enough room for the link/)).toBeVisible();
	await expect.element(editor).toHaveValue(body);
});
