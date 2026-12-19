import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import ProsePreview from './ProsePreview.svelte';

const source = '*The crossing*';
const createdAt = '2026-01-02T00:00:00Z';

afterEach(() => {
	vi.unstubAllGlobals();
});

// A raw HTML insertion would turn the text into an interactive link. Sending
// an editor update automatically would disclose an unsubmitted draft.
it('renders inert text and semantic headings only after an explicit preview', async () => {
	const text = '<a href="/">The crossing</a>';
	const nodes = [{ tag: 'h2', children: [{ tag: 'em', children: [{ text }] }] }];
	const request = vi.fn(async () => Response.json({ nodes }));
	vi.stubGlobal('fetch', request);
	const screen = await render(ProsePreview, { source, createdAt });
	expect(request).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Preview Typst' }).click();
	const preview = screen.getByRole('region', { name: 'Typst preview' });
	await expect.element(preview.getByRole('heading', { name: text, level: 2 })).toBeVisible();
	await expect.element(preview.getByRole('link')).not.toBeInTheDocument();
	await screen.rerender({ source, createdAt: '2026-01-03T00:00:00Z' });
	await expect.element(preview).not.toBeInTheDocument();
	expect(request).toHaveBeenCalledOnce();
});

// A slow reply must not outlive its original draft, even if the user later
// returns to the same words. Invalid content must never render a partial preview.
it('cancels the old draft on edit and rejects an unsafe replacement', async () => {
	const pending = Promise.withResolvers<Response>();
	let signal: AbortSignal | null | undefined;
	vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) => {
		signal = init?.signal;

		return pending.promise;
	});

	const screen = await render(ProsePreview, { source });
	const button = screen.getByRole('button', { name: 'Preview Typst' });
	await button.click();
	await expect.element(screen.getByRole('status')).toBeVisible();
	await screen.rerender({ source: 'New draft' });
	expect(signal?.aborted).toBe(true);
	pending.resolve(Response.json({ nodes: [{ text: 'Old draft' }] }));
	const nodes = [{ text: 'Partial' }, { tag: 'iframe', children: [] }];
	vi.stubGlobal('fetch', async () => Response.json({ nodes }));
	await button.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect
		.element(screen.getByRole('region', { name: 'Typst preview' }))
		.not.toBeInTheDocument();
});
