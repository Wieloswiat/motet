import { tick } from 'svelte';
import { fromStore, writable } from 'svelte/store';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import type { at_motet_pilot_createpost as create } from '@motet/lexicons';
import { notifyAccounts } from '#lib/components/accounts.js';
import '../../app.css';
import Attachments from './Attachments.svelte';
import Gallery from './Gallery.svelte';
import { makeImage } from './images.js';

const author = 'did:web:alice.test';
const actor = 'did:web:bob.test';
const world = 'did:web:harbour.test';
const scene = 'pier';
const alt = 'Two swallows';

const post = {
	admission: { uri: `at://${world}/at.motet.pilot.admission/1`, cid: 'admitted' },
	uri: `at://${author}/at.motet.pilot.post/1`,
	cid: 'version',
	author,
	place: { epoch: 0, seq: 1 },
	value: { images: [{ alt }, { alt: 'Old lighthouse' }] }
};

const target = { world: encodeURIComponent(world), scene };

async function compose() {
	const images = fromStore(writable<create.CreatePostInput['images']>());
	let busy = false;

	const view = await render(Attachments, {
		author,
		world,
		scene,
		disabled: false,
		get images() {
			return images.current;
		},
		set images(value) {
			images.current = value;
		},
		get busy() {
			return busy;
		},
		set busy(value) {
			busy = value;
		}
	});

	const picker = view.getByLabelText('Attach images');
	const description = view.getByRole('textbox', { name: 'Describe image 1' });

	return { view, picker, description, images, blocked: () => busy };
}

async function png() {
	const canvas = new OffscreenCanvas(16, 32);
	canvas.getContext('2d')?.fillRect(0, 0, 16, 32);

	return canvas.convertToBlob();
}

async function photo() {
	const canvas = new OffscreenCanvas(1600, 800);
	canvas.getContext('2d')?.fillRect(0, 0, 1000, 500);
	const jpeg = await canvas.convertToBlob({ type: 'image/jpeg' });
	const comment = 'location marker';
	const header = new Uint8Array([0xff, 0xfe, 0, comment.length + 2]);

	return new File([jpeg.slice(0, 2), header, comment, jpeg.slice(2)], 'location.jpg', {
		type: 'image/jpeg'
	});
}

function hide() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// A full file, swapped descriptions or a blank alt would publish something the author never approved.
it('preserves the reviewed pixels and captions when removing a photo on a phone', async () => {
	await page.viewport(360, 800);
	const { view, picker, description, images, blocked } = await compose();
	const file = await photo();
	const small = await png();
	await picker.upload([file, new File([small], 'map.png', { type: 'image/png' })]);
	await expect.element(description).toHaveFocus();
	const first = images.current?.[0];

	if (!first) throw new Error('Missing photo');
	const raw = atob(first.jpeg);
	expect(raw).not.toContain('location marker');
	expect(raw.length).toBeLessThanOrEqual(240_000);
	const bitmap = await createImageBitmap(new Blob([Uint8Array.from(raw, (c) => c.charCodeAt(0))]));
	expect(bitmap.width).toBeLessThanOrEqual(1024);
	expect(bitmap.width).toBe(2 * bitmap.height);
	bitmap.close();
	await description.fill(alt);
	const second = view.getByRole('textbox', { name: 'Describe image 2' });
	await second.fill('  ');
	expect(blocked()).toBe(true);
	await second.fill('船'.repeat(700));
	expect(blocked()).toBe(true);
	await second.fill('Map of the harbour');
	expect(blocked()).toBe(false);
	const reviewed = images.current?.[1];
	await picker.upload([file, file, file]);
	await expect.element(view.getByRole('alert')).toBeVisible();
	await view.getByRole('button', { name: 'Remove image 1' }).click();
	await expect.element(description).toHaveFocus();
	await expect.element(description).toHaveValue('Map of the harbour');
	expect(images.current).toEqual([reviewed]);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
	await view.getByRole('button', { name: 'Remove image 1' }).click();
	await expect.element(picker).toHaveFocus();
	expect(images.current).toBeUndefined();
});

// Phone pickers can hide the browser. Resuming on visibility alone would expose old captions to another player.
it('conceals the previous selection until the same account returns from a picker', async () => {
	const { picker, description, images, blocked } = await compose();
	await picker.upload(await photo());
	await description.fill(alt);
	picker.element().dispatchEvent(new Event('click', { bubbles: true }));
	hide();
	await expect.element(description).not.toBeInTheDocument();
	expect(blocked()).toBe(true);
	notifyAccounts([{ did: author, handle: 'alice.test' }]);
	await expect.element(description).toHaveValue(alt);
	picker.element().dispatchEvent(new Event('cancel'));
	hide();
	expect(images.current).toBeUndefined();
	await expect.element(description).not.toBeInTheDocument();
});

// An oversized header can ask for gigabytes of pixels despite a tiny file. Reject it before decoding.
it('checks source dimensions and file signatures before decoding', async () => {
	const data = await (await png()).arrayBuffer();
	const decode = vi.spyOn(window, 'createImageBitmap');
	const signal = new AbortController().signal;
	await expect(
		makeImage(new File([data], 'photo.jpg', { type: 'image/jpeg' }), signal)
	).rejects.toThrow();
	new DataView(data).setUint32(16, 8192);
	new DataView(data).setUint32(20, 8192);
	await expect(
		makeImage(new File([data], 'photo.png', { type: 'image/png' }), signal)
	).rejects.toThrow();
	expect(decode).not.toHaveBeenCalled();
});

// A late decoder must not reattach the selected image in a new account.
it('drops an unfinished selection on an account change', async () => {
	const { picker, images, description } = await compose();
	const file = await photo();
	const bitmap = await createImageBitmap(file);
	const pending = Promise.withResolvers<ImageBitmap>();
	const decode = vi.spyOn(window, 'createImageBitmap').mockReturnValue(pending.promise);
	await picker.upload(file);
	await expect.poll(() => decode.mock.calls.length).toBe(1);
	window.dispatchEvent(new Event('motet:stale-account'));
	pending.resolve(bitmap);
	await expect.poll(() => bitmap.width).toBe(0);
	expect(images.current).toBeUndefined();
	await expect.element(description).not.toBeInTheDocument();
});

// A record URL could bypass access checks. A failed next image must not inherit the previous image or expose its caption.
it('shows only images checked for this account, place and version, and revokes each preview', async () => {
	await page.viewport(1100, 800);
	const revoke = vi.spyOn(URL, 'revokeObjectURL');
	const requests: Request[] = [];
	const jpeg = await makeImage(await photo(), new AbortController().signal);
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(new Request(url, init));

		return Response.json({
			jpeg: requests.length === 2 ? 'https://other.invalid/image.jpg' : jpeg
		});
	});
	const view = await render(Gallery, { props: { actor, post, target } });
	const image = () => view.container.querySelector('img');
	expect(view.container.textContent).not.toContain(alt);
	expect(requests).toHaveLength(0);
	await view.getByRole('button', { name: 'View 2 images' }).click();
	await expect.poll(() => image()?.naturalWidth).toBe(1024);
	expect(image()?.alt).toBe(alt);
	const url = image()?.src;
	const [request] = requests;
	expect(request.mode).toBe('same-origin');
	expect(request.redirect).toBe('error');
	expect(request.cache).toBe('no-store');
	expect(request.headers.get('X-Motet-Account')).toBe(actor);
	expect(await request.json()).toEqual({
		actor,
		world,
		scene,
		admission: post.admission,
		post: { uri: post.uri, cid: post.cid },
		index: 0
	});
	await view.getByRole('button', { name: 'Next image' }).click();
	await expect.element(view.getByText('Image unavailable.')).toBeVisible();
	expect(revoke).toHaveBeenCalledWith(url);
	expect(image()).toBeNull();
	expect(view.container.textContent).not.toContain('Old lighthouse');
	await view.getByRole('button', { name: 'Previous image' }).click();
	await expect.poll(() => image()?.naturalWidth).toBe(1024);
	const second = image()?.src;
	hide();
	expect(image()).toBeNull();
	expect(revoke).toHaveBeenCalledWith(second);
});

// A server can finish after a safety change even when fetch has been aborted.
it('discards late image bytes after the reader restricts the post', async () => {
	const pending = Promise.withResolvers<Response>();
	const jpeg = await makeImage(await photo(), new AbortController().signal);
	const requests: Request[] = [];
	vi.stubGlobal('fetch', (url: string, init: RequestInit) => {
		requests.push(new Request(url, init));

		return pending.promise;
	});
	const view = await render(Gallery, { props: { actor, post, target } });
	await view.getByRole('button', { name: 'View 2 images' }).click();
	await expect.element(view.getByText('Loading image…')).toBeVisible();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await tick();
	expect(requests[0].signal.aborted).toBe(true);
	pending.resolve(Response.json({ jpeg }));
	await pending.promise;
	await tick();
	expect(view.container.querySelector('img')).toBeNull();
	expect(view.container.textContent).not.toContain(alt);
});
