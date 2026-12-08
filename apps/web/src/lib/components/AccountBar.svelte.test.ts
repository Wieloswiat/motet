import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import '../../app.css';
import AccountBar from './AccountBar.svelte';

const session = { did: 'did:plc:cbkjy5n7bk3ax2wplmtjofq2', handle: 'alice.motet.test' };

afterEach(() => {
	vi.unstubAllGlobals();
	updatePreferences(DEFAULT_PREFERENCES);
});

// A reader must not lose keyboard focus or the appearance controls when
// the signed-in header replaces its text with an avatar.
it('opens one account panel by keyboard and returns focus on Escape', async () => {
	const screen = await render(AccountBar, { session });
	const trigger = screen.getByRole('button', { name: 'Account menu' });
	const panel = screen.getByRole('dialog', { name: 'Account' });

	expect(screen.getByRole('button', { name: 'Sign out' }).elements()).toHaveLength(0);
	expect(
		screen
			.getByText(session.handle, { exact: true })
			.elements()
			.some((node) => node.checkVisibility())
	).toBe(false);
	await userEvent.tab();
	await expect.element(trigger).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(panel.getByText(session.handle, { exact: true })).toBeVisible();
	await expect.element(panel.getByRole('button', { name: 'Sign out' })).toBeVisible();

	await panel.getByText('Appearance', { exact: true }).click();
	const dark = panel.getByRole('button', { name: 'Dark', exact: true });

	await dark.click();
	await expect.element(dark).toHaveAttribute('aria-pressed', 'true');
	expect(screen.getByRole('dialog').elements()).toHaveLength(1);
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
	expect(screen.getByRole('dialog').elements()).toHaveLength(0);
});

// A failed request must still reach a reader as visible feedback after the
// sign-out action moves inside the account panel.
it('reports a failed sign-out inside the account panel', async () => {
	vi.stubGlobal('fetch', () => Promise.reject(new TypeError('network down')));
	const screen = await render(AccountBar, { session });

	await screen.getByRole('button', { name: 'Account menu' }).click();
	const panel = screen.getByRole('dialog', { name: 'Account' });

	await panel.getByRole('button', { name: 'Sign out', exact: true }).click();
	await expect
		.element(panel.getByRole('alert'))
		.toHaveTextContent('Could not sign out. Please try again.');
});

// A guest must be able to set appearance without having an account.
it('keeps sign-in and appearance independently reachable for a guest', async () => {
	const screen = await render(AccountBar, { session: null });

	await expect.element(screen.getByRole('link', { name: 'Sign in', exact: true })).toBeVisible();
	await screen.getByRole('button', { name: 'Appearance' }).click();
	const panel = screen.getByRole('dialog', { name: 'Reading and appearance' });
	const toggle = panel.getByRole('switch', { name: 'Reduce motion' });

	await toggle.click();
	await expect.element(toggle).toBeChecked();
});
