import { expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import FormatBar from './FormatBar.svelte';

// Nesting a page link would leave both addresses visible and lose the original destination.
it('returns to the selected words without changing a link or a code sample', async () => {
	const world = 'did:web:harbour.test';

	const page = {
		page: '3mbw7n5hz2222',
		cid: 'current',
		title: 'Old road',
		updatedAt: '2026-02-04T08:13:00Z',
		links: [],
		matches: true,
		stub: false
	};

	const body = '[Hearth](/profile/did%3Aweb%3Aalice.test) and `Hearth`';

	const screen = await render(FormatBar, {
		world,
		pages: [page],
		body,
		disabled: false,
		onchange: vi.fn()
	});

	const text = screen.getByRole('textbox', { name: 'Page text' });
	const editor = text.element();

	if (!(editor instanceof HTMLTextAreaElement)) throw new Error('Expected editable page text');

	for (const start of [body.indexOf('Hearth'), body.lastIndexOf('Hearth')]) {
		editor.setSelectionRange(start, start + 6, 'backward');
		await screen.getByRole('button', { name: 'Insert link' }).click();
		await screen.getByRole('option', { name: /Old road/ }).click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(text).toHaveFocus();
		await expect.element(text).toHaveValue(body);
		expect(editor.selectionStart).toBe(start);
		expect(editor.selectionEnd).toBe(start + 6);
		expect(editor.selectionDirection).toBe('backward');
	}
});
