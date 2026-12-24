import { tick } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import CharacterMark from './CharacterMark.svelte';
import { portraitUrl } from './portrait.js';

const author = 'did:plc:abcdefghijklmnopqrstuvwx';

const card = {
	uri: `at://${author}/at.motet.pilot.character/3jzfcijpj2z2a`,
	rkey: '3jzfcijpj2z2a',
	cid: 'bafy-first',
	createdAt: '2026-03-01T12:15:00Z',
	name: 'Tern',
	hasPortrait: true
};

const src = portraitUrl(author, card);

function jpeg() {
	const canvas = new OffscreenCanvas(48, 64);
	canvas.getContext('2d')?.fillRect(0, 0, 48, 64);

	return canvas.convertToBlob({ type: 'image/jpeg' });
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// A revoked cookie breaks a same-origin image. A reused URL could keep a deleted portrait visible.
it('shows the pinned public JPEG anonymously and releases it on removal', async () => {
	const revoke = vi.spyOn(URL, 'revokeObjectURL');
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(input, init));

		return new Response(await jpeg());
	});
	const view = await render(CharacterMark, { name: card.name, src });
	const image = () => view.container.querySelector('img');
	await expect.poll(() => image()?.naturalWidth).toBe(48);
	const url = image()?.src;
	expect(requests).toHaveLength(1);
	const [request] = requests;
	expect(request.credentials).toBe('omit');
	expect(request.cache).toBe('no-store');
	expect(request.redirect).toBe('error');
	expect(Object.fromEntries(new URL(request.url).searchParams)).toEqual({
		author,
		rkey: card.rkey,
		cid: card.cid
	});

	await view.rerender({ src: undefined });
	expect(image()).toBeNull();
	expect(revoke).toHaveBeenCalledWith(url);
});

// Even if the old body finishes after cancellation, never paint it over a refused replacement.
it.each([
	{ status: 404, type: 'image/jpeg' },
	{ status: 200, type: 'image/svg+xml' }
])('keeps initials when switching to a refused card ($status $type)', async ({ status, type }) => {
	const bytes = await jpeg();
	const pending = Promise.withResolvers<Blob>();
	const previous = new Response(bytes);
	const read = vi.spyOn(previous, 'blob').mockReturnValue(pending.promise);
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(input, init));

		if (requests.length === 1) return previous;

		return new Response(bytes, { status, headers: { 'content-type': type } });
	});
	const view = await render(CharacterMark, { name: card.name, src });
	await expect.poll(() => read.mock.calls.length).toBe(1);
	await view.rerender({
		name: 'Little Gull',
		src: portraitUrl(author, { ...card, cid: 'bafy-next' })
	});
	await expect.poll(() => requests.length).toBe(2);
	expect(requests[0].signal.aborted).toBe(true);
	pending.resolve(bytes);
	await pending.promise;
	await tick();
	expect(view.container.querySelector('img')).toBeNull();
	expect(view.container.textContent).toContain('LG');
});
