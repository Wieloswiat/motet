import { page as appPage } from '$app/state';
import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import LoreEditor from '#lib/lore/Editor.svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import '../../app.css';
import CharacterForm from '../../routes/characters/CharacterForm.svelte';
import Settings from '../../routes/settings/+page.svelte';
import AccountBar from './AccountBar.svelte';
import AccountGuard from './AccountGuard.svelte';

const session = { did: 'did:plc:cbkjy5n7bk3ax2wplmtjofq2', handle: 'alice.motet.test' };
const other = { did: 'did:plc:e4jxp6zbu2rdl6khd3vngosy', handle: 'bob.motet.test' };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	updatePreferences(DEFAULT_PREFERENCES);
});

// A reader must not lose keyboard focus or the appearance controls when
// the signed-in header replaces its text with an avatar.
it('opens one account panel by keyboard and returns focus on Escape', async () => {
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json({ accounts: [session] })));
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
	await expect
		.element(panel.getByRole('link', { name: 'Profile' }))
		.toHaveAttribute('href', '/settings#profile');

	const dark = panel.getByRole('button', { name: 'Dark', exact: true });

	await dark.click();
	await expect.element(dark).toHaveAttribute('aria-pressed', 'true');
	expect(screen.getByRole('dialog').elements()).toHaveLength(1);
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
	expect(screen.getByRole('dialog').elements()).toHaveLength(0);
});

// Closing a network error would expose an unverified editor. Treating the
// outage as a confirmed account change could discard its unsaved text.
it('protects an editor until a failed sign-out can be checked', async () => {
	vi.stubGlobal('fetch', () => Promise.reject(new TypeError('network down')));
	const guard = await render(AccountGuard, { active: session.did });
	const screen = await render(AccountBar, { session });

	const form = await render(CharacterForm, { player: session });
	const name = form.getByRole('textbox', { name: 'Name', exact: true });
	await name.fill('Osprey');
	vi.stubGlobal('confirm', () => true);
	await screen.getByRole('button', { name: 'Account menu' }).click();
	const panel = screen.getByRole('dialog', { name: 'Account', exact: true });

	await panel.getByRole('button', { name: `Sign out of @${session.handle}` }).click();
	await expect.element(guard.getByRole('alert')).toHaveTextContent(/connection/);
	await userEvent.keyboard('{Escape}');
	await expect.element(guard.getByRole('button', { name: 'Close' })).not.toBeInTheDocument();
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json({ accounts: [session] })));
	await guard.getByRole('button', { name: 'Check again' }).click();
	await expect.element(guard.getByRole('dialog')).not.toBeInTheDocument();
	await expect.element(name).toHaveValue('Osprey');
});

// A dropped reply does not mean that sign-out failed. Escape must not
// restore the old page while the outcome is unknown or after revocation.
it('checks a lost sign-out reply and locks the signed-out tab', async () => {
	const verification = Promise.withResolvers<Response>();
	let signedOut = false;
	vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) => {
		if (init?.method === 'POST') {
			signedOut = true;

			return Promise.reject(new TypeError('reply lost'));
		}

		return signedOut
			? verification.promise
			: Promise.resolve(Response.json({ accounts: [session] }));
	});
	const guard = await render(AccountGuard, { active: session.did });
	const screen = await render(AccountBar, { session });
	await screen.getByRole('button', { name: 'Account menu' }).click();
	await screen.getByRole('button', { name: 'Sign out', exact: true }).click();
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	await expect.element(dialog.getByRole('status')).toBeVisible();
	await userEvent.keyboard('{Escape}');
	await expect.element(dialog).toBeVisible();
	verification.resolve(Response.json({ accounts: [] }));
	await expect.element(dialog.getByRole('alert')).toHaveTextContent(/signed out/);
	await userEvent.keyboard('{Escape}');
	await expect.element(dialog.getByRole('button', { name: 'Check again' })).toBeVisible();
});

// A public lore page can become an editor without navigating. Cover it before
// the tab returns, and don't unlock just because the author is a saved account.
it('keeps unsent lore covered until its writer is active again', async () => {
	vi.spyOn(appPage, 'route', 'get').mockReturnValue({ id: '/w/[world]/lore' });
	let accounts = [other, session];
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json({ accounts })));
	const guard = await render(AccountGuard, { active: session.did });

	const form = await render(LoreEditor, {
		world: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa',
		actor: session.did,
		pages: [],
		mode: 'create',
		oncancel: vi.fn()
	});

	const body = form.getByRole('textbox', { name: 'Page text' });
	await body.fill('Beyond the river');
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	await expect.element(dialog).toBeVisible();
	hidden.mockReturnValue(false);
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(dialog.getByRole('alert')).toHaveTextContent(/another account/);
	accounts = [session, other];
	await dialog.getByRole('button', { name: 'Check again' }).click();
	await expect.element(dialog).not.toBeInTheDocument();
	await expect.element(body).toHaveValue('Beyond the river');
});

// A public search or scene list can still show saved searches and places.
// A sign-out in another browser won't fire a local account event.
it.each(['/search', '/w/[world]/play'] as const)(
	'covers saved data on %s after a remote sign-out without waiting for input',
	async (id) => {
		vi.spyOn(appPage, 'route', 'get').mockReturnValue({ id });
		vi.stubGlobal('fetch', async () => Response.json({ accounts: [] }));
		vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });

		try {
			const guard = await render(AccountGuard, { active: session.did });
			await vi.advanceTimersByTimeAsync(60_000);
			const dialog = guard.getByRole('dialog', { name: 'Check your account' });
			await expect.element(dialog.getByRole('alert')).toHaveTextContent(/signed out/);
		} finally {
			vi.useRealTimers();
		}
	}
);

// A signed-out reader has no editor to guard and should not need a connection
// to keep reading an already open scene.
it('leaves a guest scene readable without background account requests', async () => {
	vi.spyOn(appPage, 'route', 'get').mockReturnValue({ id: '/w/[world]/play/[scene]' });
	const request = vi.fn(() => Promise.reject(new TypeError('offline')));
	vi.stubGlobal('fetch', request);
	vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });

	try {
		const guard = await render(AccountGuard, {});
		await vi.advanceTimersByTimeAsync(60_000);
		window.dispatchEvent(new PageTransitionEvent('pagehide'));
		expect(request).not.toHaveBeenCalled();
		expect(guard.getByRole('dialog').elements()).toHaveLength(0);
	} finally {
		vi.useRealTimers();
	}
});

// A response that predates a switch cannot unlock a restored document.
it('keeps a returning page covered when the account changes during verification', async () => {
	const verification = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => verification.promise);
	const guard = await render(AccountGuard, { active: session.did });
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	await expect.element(dialog.getByRole('status')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	verification.resolve(Response.json({ accounts: [session] }));
	await userEvent.keyboard('{Escape}');
	await expect.element(dialog.getByRole('button', { name: 'Check again' })).toBeVisible();
});

// A switch can take longer than closing the menu and starting a new draft.
// A failed attempt must return control and keep the editor's leave guard armed.
it('blocks new edits until a switch settles, then releases the editor on failure', async () => {
	const pending = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) =>
		init?.method === 'POST'
			? pending.promise
			: Promise.resolve(Response.json({ accounts: [session, other] }))
	);
	const guard = await render(AccountGuard, { active: session.did });
	const screen = await render(AccountBar, { session });
	const form = await render(CharacterForm, { player: session });
	const name = form.getByRole('textbox', { name: 'Name', exact: true });
	const field = name.element();

	if (!(field instanceof HTMLInputElement)) throw new Error('Expected character name input.');
	const trigger = screen.getByRole('button', { name: 'Account menu' });
	await trigger.click();
	await screen.getByRole('button', { name: `Switch to ${other.handle}` }).click();
	await userEvent.keyboard('{Escape}{Escape}');
	field.focus();
	expect(document.activeElement).not.toBe(field);
	pending.resolve(Response.error());
	await expect.element(guard.getByRole('alert')).toHaveTextContent(/Could not switch/);
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
	await name.fill('After the switch failed');
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
});

// A stale tab must not change the active account. Checking only at menu
// open leaves a race between loading the accounts and clicking a switch.
it('pins switches to the visible account and protects work when a tab becomes stale', async () => {
	let active = session;
	const changes: Request[] = [];
	vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => {
		const request = new Request(input, init);

		if (request.method === 'POST') {
			changes.push(request);

			return Promise.resolve(new Response(null, { status: 409 }));
		}

		return Promise.resolve(Response.json({ accounts: [active, other] }));
	});
	const screen = await render(AccountBar, { session });
	await screen.getByRole('button', { name: 'Account menu' }).click();
	const guard = await render(AccountGuard, { active: session.did });
	const change = screen.getByRole('button', { name: `Switch to ${other.handle}` });
	window.addEventListener('motet:before-sign-out', (event) => event.preventDefault(), {
		once: true
	});
	await change.click();
	expect(changes).toHaveLength(0);
	active = other;
	await change.click();
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	await expect.element(dialog).toBeVisible();
	expect(changes).toHaveLength(1);
	expect(changes[0]?.headers.get('X-Motet-Account')).toBe(session.did);
	expect((await changes[0]?.formData())?.get('did')).toBe(other.did);
	await userEvent.keyboard('{Escape}{Escape}');
	await expect.element(dialog).toBeVisible();
	const modal = dialog.element();

	if (!(modal instanceof HTMLDialogElement)) throw new Error('Expected the account dialog.');
	// Browsers can also deliver a close request that cannot be cancelled.
	modal.close();
	await expect.element(dialog).toBeVisible();
	active = session;
	await dialog.getByRole('button', { name: 'Check again' }).click();
	await expect.element(dialog).not.toBeInTheDocument();
});

// A switch back to the same DID can leave Settings mounted with a new second account.
// A stale count hides both the switch to that account and the option to sign out of all.
it('refreshes the saved accounts in open Settings when the original player returns', async () => {
	await page.viewport(1200, 800);
	let accounts = [session];
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json({ accounts })));
	const guard = await render(AccountGuard, { active: session.did });

	const settings = await render(Settings, {
		params: {},
		data: { session, canManageInvites: false, playerDomain: null, memberPlayEnabled: false }
	});

	await expect
		.element(settings.getByRole('button', { name: 'Sign out', exact: true }))
		.toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	const dialog = guard.getByRole('dialog', { name: 'Check your account' });
	await expect.element(dialog).toBeVisible();
	accounts = [session, other];
	await dialog.getByRole('button', { name: 'Check again' }).click();
	await expect
		.element(settings.getByRole('button', { name: `Switch to ${other.handle}` }))
		.toBeVisible();
	await expect
		.element(settings.getByRole('button', { name: `Sign out of @${session.handle}` }))
		.toBeVisible();
	await expect
		.element(settings.getByRole('button', { name: 'Sign out all accounts in this browser' }))
		.toBeVisible();
});

// A native close can arrive after navigation. A stale lock must not reopen
// the old dialog or take focus from the document the player returned to.
it('ignores a queued account close after the guard is unmounted', async () => {
	const guard = await render(AccountGuard, { active: session.did });
	window.dispatchEvent(new Event('motet:stale-account'));
	const modal = guard.getByRole('dialog', { name: 'Check your account' }).element();

	if (!(modal instanceof HTMLDialogElement)) throw new Error('Expected the account dialog.');

	const closed = new Promise<void>((resolve) => {
		modal.addEventListener('close', () => resolve(), { once: true });
	});

	modal.close();
	await guard.unmount();
	const next = await render(AccountBar, { session: null });
	const link = next.getByRole('link', { name: 'Sign in', exact: true });
	link.element().focus();
	await closed;
	expect(modal.open).toBe(false);
	await expect.element(link).toHaveFocus();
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
