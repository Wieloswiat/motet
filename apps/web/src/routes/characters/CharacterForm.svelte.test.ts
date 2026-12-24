import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import CharacterForm from './CharacterForm.svelte';

const player = { did: 'did:plc:abcdefghijklmnopqrstuvwx', handle: 'player.test' };

afterEach(() => {
	vi.unstubAllGlobals();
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
	await form.getByText('Character details').click();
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
