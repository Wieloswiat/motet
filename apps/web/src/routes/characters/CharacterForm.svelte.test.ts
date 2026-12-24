import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import CharacterForm from './CharacterForm.svelte';

const original = location.href;
const player = { did: 'did:plc:abcdefghijklmnopqrstuvwx', handle: 'player.test' };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	history.replaceState(history.state, '', original);
	sessionStorage.removeItem(`motet.publishCharacter.v1:${player.did}`);
});

// Switching accounts replaces the document before an unpublished card has a saved copy.
it('keeps new character text when the player cancels an account change', async () => {
	vi.stubGlobal('confirm', () => false);
	const form = await render(CharacterForm, { player });
	const summary = form.getByRole('textbox', { name: 'Summary (optional)' });

	const switchAccount = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(switchAccount()).toBe(true);
	await summary.fill('Private notes');
	expect(switchAccount()).toBe(false);
	await expect.element(summary).toHaveValue('Private notes');
	await summary.fill('');
	expect(switchAccount()).toBe(true);
});

// A lost receipt may hide a successful publication. A fresh key on retry would duplicate it.
it('restores a pending public card only for its player and only retries on request', async () => {
	const attempts: string[] = [];
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		attempts.push(String(init.body));

		return Promise.reject(new TypeError('response lost'));
	});
	const form = await render(CharacterForm, { player });
	await userEvent.fill(form.getByRole('textbox', { name: 'Name' }), 'Tern');
	await userEvent.fill(form.getByRole('textbox', { name: 'Summary (optional)' }), 'Navigator');
	await userEvent.fill(form.getByRole('textbox', { name: 'Epithet' }), 'Wanderer');
	await form.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(form.getByRole('alert')).toBeVisible();
	await form.unmount();

	const other = await render(CharacterForm, {
		player: { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'other.test' }
	});

	await expect.element(other.getByRole('textbox', { name: 'Name' })).toHaveValue('');
	await other.unmount();

	const retry = await render(CharacterForm, { player });
	await expect.element(retry.getByRole('textbox', { name: 'Name' })).toHaveValue('Tern');
	await expect
		.element(retry.getByRole('textbox', { name: 'Summary (optional)' }))
		.toHaveValue('Navigator');
	await expect.element(retry.getByRole('textbox', { name: 'Epithet' })).toHaveValue('Wanderer');
	expect(attempts).toHaveLength(1);
	await retry.getByRole('button', { name: 'Retry publication' }).click();
	expect(attempts).toHaveLength(2);
	expect(attempts[1]).toEqual(attempts[0]);
});

// A moved account can refuse a text-only card. Cancelling renewal must not lose
// the reviewed text, start a second card or publish without another click.
it('offers renewal without a portrait and only retries the reviewed card', async () => {
	const denied = () => Response.json({ error: 'OAuthSessionRequired' }, { status: 403 });
	const requests = replies(denied(), Response.error(), denied());
	const first = await render(CharacterForm, { player });
	await first.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await first.getByRole('textbox', { name: 'Traits' }).fill('Navigator');
	await first.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(first.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(first.getByRole('alert')).not.toHaveTextContent(/portrait/i);
	await expect
		.element(first.getByRole('button', { name: 'Continue without portrait' }))
		.not.toBeInTheDocument();
	await first.unmount();

	history.replaceState(history.state, '', '?renewal=cancelled');
	const view = await render(CharacterForm, { player });
	await expect.element(view.getByText(/Permissions weren’t updated/)).toBeVisible();
	const traits = view.getByRole('textbox', { name: 'Traits' });
	await expect.element(traits).toHaveValue('Navigator');
	expect(requests).toHaveLength(1);
	const retry = view.getByRole('button', { name: 'Retry publication' });
	await retry.click();
	await expect.element(view.getByText(/Publication was not confirmed/)).toBeVisible();
	await retry.click();
	await expect.element(view.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(traits).toBeDisabled();
	expect(requests).toHaveLength(3);
	expect(requests[1]).toEqual(requests[0]);
	expect(requests[2]).toEqual(requests[0]);
});

async function portraitFile() {
	const canvas = new OffscreenCanvas(1200, 800);
	const brush = canvas.getContext('2d');

	if (!brush) throw new Error('Canvas unavailable');
	brush.fillStyle = '#19557f';
	brush.fillRect(300, 0, 600, 800);
	const image = await canvas.convertToBlob();

	return new File([image], 'photo.png', { type: 'image/png' });
}

// Selecting a portrait alone is an unsaved change. Preview must not upload the file or reveal its uncropped edges.
it('protects the portrait, previews locally and publishes only the reviewed crop and public fields', async () => {
	const sent: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		sent.push(String(init.body));

		return Promise.reject(new TypeError('response lost'));
	});
	const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

	const view = await render(CharacterForm, {
		props: { player, context: { world, scene: '3jzfcijpj2z2a' } }
	});

	await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
	await expect.element(view.getByRole('button', { name: 'Remove portrait' })).toBeEnabled();
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await view.getByRole('textbox', { name: 'Relationships' }).fill('Old friends');
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await view.getByRole('button', { name: 'Relationships' }).click();
	await expect.element(view.getByText('Old friends')).toBeVisible();
	await view.getByRole('button', { name: 'Back to fields' }).click();
	await expect
		.element(view.getByRole('textbox', { name: 'Relationships' }))
		.toHaveValue('Old friends');
	expect(sent).toHaveLength(0);
	await view.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	const body = JSON.parse(sent[0]);
	expect(body).toEqual({
		author: player.did,
		name: 'Tern',
		sheet: { relationships: 'Old friends' },
		op: expect.any(String),
		portraitJpeg: expect.stringMatching(/^\/9j\//)
	});
	const data = Uint8Array.from(atob(body.portraitJpeg), (c) => c.charCodeAt(0));
	const crop = await createImageBitmap(new Blob([data]));
	expect(crop.width * 4).toBe(crop.height * 3);
	expect(crop.height).toBeLessThanOrEqual(1024);
	crop.close();
});

// Older grants can publish text. Dropping the portrait must not also discard or publish the biography.
it.each(['immediately', 'after cancelling renewal'])(
	'lets an author remove a refused portrait and review the same text %s',
	async (when) => {
		const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
		let view = await render(CharacterForm, { player });
		await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
		await view.getByRole('textbox', { name: 'Appearance' }).fill('A navy coat');
		await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
		await view.getByRole('button', { name: 'Publish character' }).click();

		if (when === 'after cancelling renewal') {
			await expect.element(view.getByRole('button', { name: 'Update permissions' })).toBeVisible();
			await view.unmount();
			history.replaceState(history.state, '', '?renewal=cancelled');
			view = await render(CharacterForm, { player });
			await expect.element(view.getByText(/Permissions weren’t updated/)).toBeVisible();
		}

		await view.getByRole('button', { name: 'Continue without portrait' }).click();
		await expect
			.element(view.getByRole('textbox', { name: 'Appearance' }))
			.toHaveValue('A navy coat');
		expect(requests).toHaveLength(1);
		await view.getByRole('button', { name: 'Publish character' }).click();
		await expect
			.poll(() => requests[1])
			.toEqual({
				author: player.did,
				op: expect.any(String),
				name: 'Tern',
				sheet: { appearance: 'A navy coat' }
			});
	}
);

// A fresh denial after a lost reply must not free a new operation that could duplicate the first.
it.each(['first try', 'retry after refusal'])(
	'keeps the reviewed portrait and operation after a lost %s followed by a denial',
	async (when) => {
		const denied = () => Response.json({ error: 'OAuthSessionRequired' }, { status: 403 });

		const requests = replies(
			...(when === 'first try' ? [] : [denied()]),
			Response.error(),
			denied()
		);

		const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

		const first = await render(CharacterForm, {
			props: { player, standalone: true, context: { world, scene: '3jzfcijpj2z2a' } }
		});

		await first.getByRole('textbox', { name: 'Name' }).fill('Tern');
		await first.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
		await first.getByRole('button', { name: 'Publish character' }).click();

		if (when === 'retry after refusal') {
			await expect
				.element(first.getByRole('button', { name: 'Continue without portrait' }))
				.toBeVisible();
			await first.getByRole('button', { name: 'Retry publication' }).click();
		}

		await expect.element(first.getByText(/Publication was not confirmed/)).toBeVisible();
		await first.unmount();

		const retry = await render(CharacterForm, {
			props: { player, standalone: true, context: { world } }
		});

		await retry.getByRole('button', { name: 'Retry publication' }).click();
		await expect.element(retry.getByRole('button', { name: 'Update permissions' })).toBeVisible();
		await expect
			.element(retry.getByRole('button', { name: 'Continue without portrait' }))
			.not.toBeInTheDocument();
		await expect.element(retry.getByRole('button', { name: 'Remove portrait' })).toBeDisabled();
		expect(requests).toHaveLength(when === 'first try' ? 2 : 3);

		for (const request of requests) {
			expect(request).toEqual(requests[0]);
			expect(request).not.toHaveProperty('returnScene');
			expect(request).not.toHaveProperty('portraitRefused');
			expect(request).not.toHaveProperty('publicationRefused');
		}
	}
);

// A retry sent with the refusal still in storage could unlock a duplicate after a lost reply.
it('does not retry until it can retire the saved permission refusal', async () => {
	const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const view = await render(CharacterForm, { player });
	await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
	await view.getByRole('button', { name: 'Publish character' }).click();
	await expect
		.element(view.getByRole('button', { name: 'Continue without portrait' }))
		.toBeVisible();
	vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
		throw new DOMException('Full', 'QuotaExceededError');
	});
	await view.getByRole('button', { name: 'Retry publication' }).click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/browser storage/);
	expect(requests).toHaveLength(1);
});
