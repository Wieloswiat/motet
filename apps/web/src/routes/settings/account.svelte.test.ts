import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import AccountGuard from '#lib/components/AccountGuard.svelte';
import '../../app.css';
import Settings from './+page.svelte';

const session = { did: 'did:plc:cbkjy5n7bk3ax2wplmtjofq2', handle: 'alice.motet.test' };
const other = { did: 'did:plc:e4jxp6zbu2rdl6khd3vngosy', handle: 'bob.motet.test' };

afterEach(() => {
	vi.unstubAllGlobals();
});

// Signing out everywhere must name its target, respect an editor veto, and lock a
// stale tab rather than retrying as the newly selected account.
it('confirms one account across browsers and never falls back to browser-wide logout', async () => {
	await page.viewport(1200, 800);
	let accept = false;
	const prompts: string[] = [];
	vi.stubGlobal('confirm', (message: string) => {
		prompts.push(message);

		return accept;
	});
	const changes: Request[] = [];
	const pending = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => {
		if (init?.method !== 'POST')
			return Promise.resolve(Response.json({ accounts: [session, other] }));
		changes.push(new Request(input, init));

		if (changes.length === 1) return pending.promise;

		return Promise.resolve(new Response(null, { status: 409 }));
	});
	const guard = await render(AccountGuard, { active: session.did });

	const screen = await render(Settings, {
		params: {},
		data: { session, canManageInvites: false, playerDomain: null, memberPlayEnabled: false }
	});

	const everywhere = screen.getByRole('button', { name: 'Sign out everywhere' });
	const local = screen.getByRole('button', { name: 'Sign out all accounts in this browser' });
	await expect.element(local).toBeVisible();
	const localButton = local.element();
	await everywhere.click();
	expect(prompts).toHaveLength(1);
	expect(prompts[0]).toContain(session.handle);
	expect(prompts[0]).not.toContain(other.handle);
	expect(changes).toHaveLength(0);
	accept = true;
	window.addEventListener('motet:before-sign-out', (event) => event.preventDefault(), {
		once: true
	});
	await everywhere.click();
	expect(changes).toHaveLength(0);
	await everywhere.click();
	await expect.element(guard.getByRole('dialog', { name: 'Updating accounts…' })).toBeVisible();
	await expect.element(localButton).toBeDisabled();
	expect(changes).toHaveLength(1);
	expect(changes[0]?.headers.get('X-Motet-Account')).toBe(session.did);
	expect(changes[0]?.url).toBe(`${location.origin}/oauth/sign-out-everywhere`);
	// The new endpoint never contacts the account host. A gateway error
	// cannot indicate a successful local logout with upstream uncertainty.
	pending.resolve(new Response(null, { status: 502 }));
	await expect.element(guard.getByRole('alert')).toHaveTextContent(/Could not sign out/);
	await guard.getByRole('button', { name: 'Close' }).click();
	await everywhere.click();
	await expect.element(guard.getByRole('button', { name: 'Check again' })).toBeVisible();
	expect(changes).toHaveLength(2);
	expect(prompts).toHaveLength(4);
});
