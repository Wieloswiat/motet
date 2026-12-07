import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import '../app.css';
import HomePage from './+page.svelte';

const localUpdate = { timeout: 1000 };

afterEach(() => {
	vi.unstubAllGlobals();
});

describe('Motet home page', () => {
	// Rendering sample Worlds at `/` misled readers into thinking fake hardcoded
	// Worlds belonged to their account. The root route must show honest sign-in
	// state, World creation, World lookup, and a clear link to `/design`.
	it('shows signed-out status, real World actions, and the design-system link without fake Worlds', async () => {
		const screen = await render(HomePage, {
			data: { session: null },
			params: {}
		});

		await expect
			.element(screen.getByRole('heading', { name: 'Motet', level: 1 }), localUpdate)
			.toBeVisible();
		await expect.element(screen.getByText('Not signed in'), localUpdate).toBeVisible();
		await expect
			.element(screen.getByRole('link', { name: 'Sign in', exact: true }), localUpdate)
			.toHaveAttribute('href', '/sign-in');
		await expect
			.element(screen.getByRole('link', { name: 'Start a World', exact: true }), localUpdate)
			.toHaveAttribute('href', '/new-world');
		await expect
			.element(
				screen.getByRole('link', { name: 'Design system & sample screens', exact: true }),
				localUpdate
			)
			.toHaveAttribute('href', '/design');
		expect(document.body.textContent).not.toContain('The Gilded Reach');
	});

	// A signed-in reader must see their authenticated handle, DID and sign-out
	// control, and a failed sign-out request must surface an alert rather than failing silently.
	it('shows the signed-in account and reports sign-out failures', async () => {
		vi.stubGlobal('fetch', () => Promise.reject(new TypeError('network down')));

		const screen = await render(HomePage, {
			data: {
				session: {
					did: 'did:plc:cbkjy5n7bk3ax2wplmtjofq2',
					handle: 'alice.motet.test'
				}
			},
			params: {}
		});

		await expect
			.element(screen.getByText('Signed in as alice.motet.test'), localUpdate)
			.toBeVisible();
		await expect
			.element(screen.getByText('did:plc:cbkjy5n7bk3ax2wplmtjofq2'), localUpdate)
			.toBeVisible();

		await screen.getByRole('button', { name: 'Sign out', exact: true }).click();
		await expect
			.element(screen.getByRole('alert'), localUpdate)
			.toHaveTextContent('Could not sign out. Please try again.');
	});

	// Blank or path-like World inputs must show an inline alert instead of
	// navigating away from the home page.
	it('validates the Open World form before navigating', async () => {
		const screen = await render(HomePage, {
			data: { session: null },
			params: {}
		});

		await screen.getByRole('button', { name: 'Open World', exact: true }).click();
		await expect
			.element(screen.getByRole('alert'), localUpdate)
			.toHaveTextContent('Enter a World handle or DID.');

		const input = screen.getByLabelText('World handle or DID');
		await userEvent.fill(input, 'https://motet.test/w/bad');
		await screen.getByRole('button', { name: 'Open World', exact: true }).click();
		await expect
			.element(screen.getByRole('alert'), localUpdate)
			.toHaveTextContent('Enter a World handle or DID, not a URL or path.');
	});
});
