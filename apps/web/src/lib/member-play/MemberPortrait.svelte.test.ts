import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import MemberCharacters from './MemberCharacters.svelte';
import type { CharacterRequest } from './characters.js';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const name = 'Birch';
const card = { id: '3jzfcijpj2z2a', author: actor, name, revision: '3jzfcijpj2z2b' };
const list = { world, actor, entries: [card] };
const alt = 'Blue scarf';

function savedPortrait() {
	const canvas = document.createElement('canvas');
	canvas.width = 120;
	canvas.height = 160;
	const jpeg = canvas.toDataURL('image/jpeg').split(',')[1];

	return { jpeg, alt };
}

async function photo() {
	const canvas = new OffscreenCanvas(1200, 800);
	canvas.getContext('2d')?.fillRect(0, 0, 1200, 800);
	const jpeg = await canvas.convertToBlob({ type: 'image/jpeg' });
	const marker = 'private location';
	const header = new Uint8Array([0xff, 0xfe, 0, marker.length + 2]);

	return new File([jpeg.slice(0, 2), header, marker, jpeg.slice(2)], 'location.jpg', {
		type: 'image/jpeg'
	});
}

async function characters() {
	const view = await render(MemberCharacters, {
		player: { did: actor, handle: 'player.test' },
		world,
		onback: () => undefined
	});

	return {
		view,
		button: (name: string) => view.getByRole('button', { name, exact: true }),
		picker: view.getByLabelText('Portrait', { exact: true }),
		description: view.getByRole('textbox', { name: 'Describe this portrait' }),
		image: () => view.container.querySelector('img')
	};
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

// A picker may background the tab. Neither its result nor an uncertain save
// should be exposed to a new account or sent through the public portrait route.
it('sends only the reviewed crop and retries the same private change after rechecking membership', async () => {
	await page.viewport(360, 800);
	const requests: Request[] = [];
	const revoke = vi.spyOn(URL, 'revokeObjectURL');

	const responses = [
		Response.json(list),
		Response.json({ ...list, actor: other }),
		Response.json(list),
		Response.error(),
		Response.json(list),
		Response.json({ ...list, superseded: true, entries: [{ ...card, portrait: savedPortrait() }] })
	];

	vi.stubGlobal('fetch', (url: string, init: RequestInit) => {
		requests.push(new Request(new URL(url, location.origin), init));

		return Promise.resolve(responses.shift() ?? Response.error());
	});

	const { view, button, picker, description, image } = await characters();
	await button('New character').click();
	await view.getByRole('textbox', { name: 'Name', exact: true }).fill(name);
	hide();
	await picker.upload(await photo());
	await button('Check character access').click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	expect(image()).toBeNull();
	await expect.element(description).not.toBeInTheDocument();
	await button('Check character access').click();
	await expect.element(description).toHaveFocus();
	const save = button('Save character');
	await description.fill('   ');
	await expect.element(save).toBeDisabled();
	await description.fill('船'.repeat(161));
	await expect.element(save).toBeDisabled();
	await description.fill('船'.repeat(160));
	await expect.element(save).toBeEnabled();
	await description.fill(alt);
	await expect.poll(() => image()?.naturalHeight).toBe(512);
	const url = image()?.src;
	expect(url).toMatch(/^blob:/);
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
	await save.click();
	await expect.element(button('Retry same change')).toBeVisible();
	await expect.element(button('Remove portrait')).toBeDisabled();
	hide();
	expect(image()).toBeNull();
	expect(revoke).toHaveBeenCalledWith(url);
	await button('Check character access').click();
	await button('Retry same change').click();
	await expect.element(view.getByText(/newer version/)).toBeVisible();
	await expect.element(save).toBeDisabled();
	await expect.element(description).toHaveValue(alt);
	await expect.poll(() => image()?.naturalHeight).toBe(512);
	expect(requests).toHaveLength(6);

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.memberCharacters`);
		expect(request.cache).toBe('no-store');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
	}

	const payload: CharacterRequest = await requests[3].json();
	expect(await requests[5].json()).toEqual(payload);
	expect(payload).toEqual({
		actor,
		world,
		action: 'create',
		op: expect.any(String),
		name,
		portrait: { jpeg: expect.any(String), alt }
	});

	if (!payload.portrait) throw new Error('Missing portrait');
	const data = atob(payload.portrait.jpeg);
	expect(data).not.toContain('private location');
	expect(data.length).toBeLessThanOrEqual(96_000);
	const crop = await createImageBitmap(new Blob([Uint8Array.from(data, (c) => c.charCodeAt(0))]));
	expect([crop.width, crop.height]).toEqual([384, 512]);
	crop.close();
});

// Upload failure must not discard the original, and a text edit must not
// upload the image again or carry a removal over to the next revision.
it('keeps the original on invalid replacement and removes it only with the author’s current revision', async () => {
	await page.viewport(1120, 800);
	const portrait = savedPortrait();
	const edited = { ...card, summary: 'Harbour pilot', revision: '3jzfcijpj2z2c' };

	const requests = replies(
		Response.json(list),
		Response.json({ ...list, entries: [{ ...card, portrait }] }),
		Response.json({ ...list, entries: [{ ...edited, portrait }] }),
		Response.json({ ...list, entries: [{ ...edited, revision: '3jzfcijpj2z2d' }], archived: true })
	);

	const { view, button, picker, description, image } = await characters();
	await view.getByRole('button', { name: /Birch/ }).click();
	await expect.element(view.getByRole('img', { name: alt })).toBeVisible();
	await button('Edit character').click();
	const decode = vi.spyOn(window, 'createImageBitmap');
	const data = new ArrayBuffer(24);
	const header = new DataView(data);
	header.setUint32(0, 0x89504e47);
	header.setUint32(4, 0x0d0a1a0a);
	header.setUint32(12, 0x49484452);
	header.setUint32(16, 8192);
	header.setUint32(20, 8192);
	await picker.upload(new File([data], 'large.png', { type: 'image/png' }));
	await expect.element(view.getByRole('alert')).toBeVisible();
	expect(decode).not.toHaveBeenCalled();
	await expect.element(description).toHaveValue(alt);
	await button('Remove portrait').click();
	expect(image()).toBeNull();
	await button('Restore portrait').click();
	await view.getByRole('textbox', { name: 'Summary (optional)' }).fill(edited.summary);
	await button('Save character').click();
	await expect.element(view.getByRole('img', { name: alt })).toBeVisible();
	await button('Edit character').click();
	await button('Remove portrait').click();
	await button('Save character').click();
	await expect.element(view.getByText('This World is archived.')).toBeVisible();
	expect(image()).toBeNull();
	await expect.element(button('Edit character')).not.toBeInTheDocument();

	const update = {
		world,
		actor,
		name,
		id: card.id,
		summary: edited.summary,
		action: 'update',
		op: expect.any(String)
	};

	expect(requests[2]).toEqual({ ...update, revision: card.revision });
	expect(requests[3]).toEqual({ ...update, revision: edited.revision, removePortrait: true });
});

// A decoder can complete after the player changes. It must not restore the
// previous editor or place a private image in a new player’s blank sheet.
it('discards a late portrait after the panel changes accounts', async () => {
	const requests = replies(
		Response.json(list),
		Response.json({ ...list, actor: other, entries: [] })
	);

	const { view, picker, button, description, image } = await characters();
	await button('New character').click();
	const file = await photo();
	const bitmap = await createImageBitmap(file);
	const pending = Promise.withResolvers<ImageBitmap>();
	const decode = vi.spyOn(window, 'createImageBitmap').mockReturnValue(pending.promise);
	await picker.upload(file);
	await expect.poll(() => decode.mock.calls.length).toBe(1);
	await expect.element(button('Save character')).toBeDisabled();
	window.dispatchEvent(new Event('motet:changing-account'));
	await view.rerender({ player: { did: other, handle: 'other.test' } });
	await button('New character').click();
	pending.resolve(bitmap);
	await expect.poll(() => bitmap.width).toBe(0);
	await expect.element(description).not.toBeInTheDocument();
	expect(image()).toBeNull();
	expect(requests[1]).toEqual({ actor: other, world, action: 'list' });
});
