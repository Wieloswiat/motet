import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
import '../app.css';
import HomePage from './+page.svelte';

const localUpdate = { timeout: 1000 };

afterEach(() => {
	localStorage.removeItem('motet.recentWorlds.v1');
});

describe('Motet home page', () => {
	// New readers should see the empty shelf and real actions, not demo Worlds or gallery routes.
	it('offers a real start action when there are no recent Worlds', async () => {
		const screen = await render(HomePage);

		await expect
			.element(screen.getByRole('heading', { name: 'Recent Worlds', level: 1 }), localUpdate)
			.toBeVisible();
		await expect.element(screen.getByText('No recent Worlds yet.'), localUpdate).toBeVisible();
		await expect
			.element(screen.getByRole('link', { name: 'Start a World', exact: true }), localUpdate)
			.toHaveAttribute('href', '/new-world');
		expect(document.querySelector('a[href^="/design"], a[href="/search"]')).toBeNull();
		expect(document.body.textContent).not.toContain('The Gilded Reach');
	});

	// The shelf must use saved visits, newest first; read order must not become alphabetical.
	it('shows stored World links in visit order', async () => {
		recordRecentWorld('amber.example.net', 'Amber Keep');
		recordRecentWorld('zelda.example.net', 'Zelda Reach');
		const screen = await render(HomePage);
		const links = screen.getByRole('list').getByRole('link');

		await expect.element(links.nth(0), localUpdate).toHaveAttribute('href', '/w/zelda.example.net');
		await expect.element(links.nth(1), localUpdate).toHaveAttribute('href', '/w/amber.example.net');
		await expect
			.element(screen.getByRole('link', { name: /Zelda Reach/ }), localUpdate)
			.toBeVisible();
		await expect
			.element(screen.getByText('No recent Worlds yet.'), localUpdate)
			.not.toBeInTheDocument();
	});

	// Lookup stays out of the way until requested and focuses the field for keyboard input.
	// Invalid requests must produce an inline alert, not navigate away or lose the open form.
	it('reveals and focuses lookup only on demand, then rejects blank and path-like input', async () => {
		const screen = await render(HomePage);
		const toggle = screen.getByRole('button', { name: 'Find a World', exact: true });
		const input = screen.getByRole('textbox', { name: 'World handle or DID' });

		await expect.element(input, localUpdate).not.toBeInTheDocument();
		toggle.element().focus();
		await userEvent.keyboard('{Enter}');
		await expect.element(toggle, localUpdate).toHaveAttribute('aria-expanded', 'true');
		await expect.element(input, localUpdate).toHaveFocus();

		await userEvent.keyboard('{Enter}');
		await expect
			.element(screen.getByRole('alert'), localUpdate)
			.toHaveTextContent('Enter a World handle or DID.');

		await userEvent.fill(input, 'https://motet.test/w/bad');
		await screen.getByRole('button', { name: 'Open World', exact: true }).click();
		await expect
			.element(screen.getByRole('alert'), localUpdate)
			.toHaveTextContent('Enter a World handle or DID, not a URL or path.');
		await expect.element(input, localUpdate).toHaveAttribute('aria-invalid', 'true');

		await toggle.click();
		await expect.element(toggle, localUpdate).toHaveAttribute('aria-expanded', 'false');
		await expect.element(input, localUpdate).not.toBeInTheDocument();
	});
});
