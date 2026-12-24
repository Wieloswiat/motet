import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { clearHistory, recordRecentWorld, setHistoryEnabled } from '#lib/motet/recent-worlds.js';
import { rememberWorld } from '#lib/world-creation/receipt.js';
import '../../app.css';
import WorldSwitcher from './WorldSwitcher.svelte';

const actor = 'did:plc:alice';
const current = { did: 'did:plc:amber', displayName: 'Amber Keep' };

afterEach(() => {
	vi.unstubAllGlobals();
	clearHistory();
	setHistoryEnabled(true);
	localStorage.removeItem(`motet.created.v1:${actor}`);
});

// On a narrow screen a clipped menu or hidden keyboard selection can strand the reader.
it('offers recent public Worlds and keyboard navigation on a phone, respecting paused history', async () => {
	await page.viewport(320, 640);
	recordRecentWorld(current);
	const screen = await render(WorldSwitcher, { current });
	const trigger = screen.getByRole('button', { name: 'Current World: Amber Keep. Switch World' });
	await userEvent.tab();
	await expect.element(trigger).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	const menu = screen.getByRole('menu', { name: /Switch World/ });
	await expect.element(menu).toBeVisible();
	const entry = menu.getByRole('menuitem', { name: /Amber Keep/ });
	await expect.element(entry).toHaveAttribute('aria-current', 'true');
	await expect.element(entry).toHaveAttribute('href', '/w/did%3Aplc%3Aamber');
	await expect.element(menu).toHaveFocus();
	await userEvent.keyboard('{End}');
	const start = menu.getByRole('menuitem', { name: 'Start a World' });
	await expect.element(menu).toHaveAttribute('aria-activedescendant', start.element().id);
	await expect.element(start).toHaveAttribute('href', '/new-world');
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
	setHistoryEnabled(false);
	await trigger.click();
	await expect
		.element(menu.getByRole('menuitem', { name: 'Find a World' }))
		.toHaveAttribute('href', '/search');
	await expect.element(entry).not.toBeInTheDocument();
});

// A scene-only notification choice must not become a watched World or a membership claim.
it('merges public shortcuts by DID and clears account activity when this tab goes stale', async () => {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		const request = new Request(new URL(url, location.origin), init);
		requests.push(request);

		if (request.headers.get('X-Motet-Account') !== actor) return Response.error();

		if (url.endsWith('.inboxSettings'))
			return Response.json({
				actor,
				subscriptions: [
					{ following: true, world: current.did, worldName: 'Old name' },
					{ following: true, world: 'did:plc:other', worldName: 'Other', scene: '1' }
				]
			});

		return Response.json({ worlds: [current] });
	});
	rememberWorld(actor, { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'new.example.net' });
	recordRecentWorld({ ...current, displayName: 'Old name' });
	const screen = await render(WorldSwitcher, { actor });
	expect(requests).toHaveLength(0);
	await screen.getByRole('button', { name: 'Switch World' }).click();
	const menu = screen.getByRole('menu');
	await expect
		.element(menu.getByRole('menuitem', { name: /Amber Keep.*Public posts.*Watching/ }))
		.toBeVisible();
	await expect
		.element(menu.getByRole('menuitem', { name: /new.example.net.*Started here/ }))
		.toBeVisible();
	expect(menu.getByRole('menuitem', { name: /Old name|Other/ }).elements()).toHaveLength(0);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(menu).not.toBeInTheDocument();
});
