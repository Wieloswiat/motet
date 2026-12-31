import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import { notifyAccounts } from './accounts.js';
import ShareMembership from './ShareMembership.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const scope = { actor, world };
const status = { ...scope, action: 'status' };
const rosterRevision = '3jzfcijpj2z2a';
const initial = { ...scope, rosterRevision, revision: 'none', consented: false };
const allowed = { ...initial, revision: '3jzfcijpj2z2b', consented: true };
const withdrawn = { ...initial, revision: '3jzfcijpj2z2c' };
const op = expect.stringMatching(/^[234567abcdefghij][2-7a-z]{12}$/);
const accept = { ...scope, action: 'accept', revision: 'none', rosterRevision, op };
const revoke = { ...scope, action: 'revoke', revision: allowed.revision, rosterRevision, op };
const button = (name: string) => page.getByRole('button', { name, exact: true });
const check = button('Check roster sharing');
const allow = button('Allow roster sharing');
const withdraw = button('Withdraw permission');
const retry = button('Retry allowing roster sharing');

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// Neither opening the control nor pressing Enter on Check gives permission. Each write must use
// both displayed revisions, including the new one returned when the player first opts in.
it('separates a keyboard check from permission to share with current and future members', async () => {
	await page.viewport(360, 800);
	const sent: Request[] = [];
	const steps = [initial, allowed, withdrawn];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		sent.push(new Request(new URL(url, location.origin), init));

		return Response.json(steps.shift());
	});
	await render(ShareMembership, scope);
	await userEvent.tab();
	await expect.element(check).toHaveFocus();
	await expect.element(allow).not.toBeInTheDocument();
	expect(sent).toHaveLength(0);
	await userEvent.keyboard('{Enter}');
	await expect.element(allow).toHaveAccessibleDescription(/current and future members.*DID/);
	await expect.element(allow).toHaveAccessibleDescription(/withdraw permission until/);
	expect(sent).toHaveLength(1);
	await userEvent.tab();
	await expect.element(allow).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(withdraw).toBeVisible();
	await expect.element(check).toHaveFocus();
	await userEvent.tab();
	await expect.element(withdraw).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(allow).toBeVisible();
	expect(await Promise.all(sent.map((request) => request.json()))).toEqual([
		status,
		accept,
		revoke
	]);

	for (const request of sent) {
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.rosterConsent`);
	}
});

// A lost receipt may hide a committed write. Retrying under a new ID or silently rebasing the
// original consent on a later roster could undo a withdrawal made in another tab.
it('retries only the exact choice and requires a fresh decision after conflict', async () => {
	const latest = { ...withdrawn, rosterRevision: '3jzfcijpj2z2d' };

	const requests = replies(
		Response.json(initial),
		Response.error(),
		Response.json(initial),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(latest),
		Response.error()
	);

	await render(ShareMembership, scope);
	await check.click();
	await allow.click();
	await expect.element(retry).toBeVisible();
	await check.click();
	await expect.element(allow).not.toBeInTheDocument();
	await retry.click();
	await expect.element(page.getByRole('alert')).toHaveTextContent(/may have changed/);
	await expect.element(retry).not.toBeInTheDocument();
	await expect.element(allow).not.toBeInTheDocument();
	await check.click();
	await expect.element(allow).toBeVisible();
	expect(requests).toEqual([status, accept, status, requests[1], status]);
	await allow.click();
	await expect.element(retry).toBeVisible();
	expect(requests[5]).toEqual({
		...accept,
		revision: latest.revision,
		rosterRevision: latest.rosterRevision
	});
});

// A failed check after a lost write could accidentally let the player send a
// second operation for the same roster. A read must never repeat the write.
it('requires a successful recheck before retrying an unresolved sharing choice exactly', async () => {
	const requests = replies(
		Response.json(allowed),
		Response.error(),
		new Response(null, { status: 503 }),
		Response.json(allowed),
		Response.json(withdrawn)
	);

	await render(ShareMembership, scope);
	const repeat = button('Retry withdrawing permission');
	await check.click();
	await withdraw.click();
	await expect.element(repeat).toBeVisible();
	await check.click();
	await expect.element(page.getByRole('alert')).toHaveTextContent(/couldn’t check/);
	await expect.element(repeat).not.toBeInTheDocument();
	await check.click();
	await expect.element(repeat).toBeEnabled();
	await expect.element(withdraw).not.toBeInTheDocument();
	expect(requests).toEqual([status, revoke, status, status]);
	await repeat.click();
	await expect.element(allow).toBeEnabled();
	expect(requests).toEqual([status, revoke, status, status, requests[1]]);
});

// A response for another player or a roster that has moved cannot prove this player opted in.
it('withholds choices and receipts that do not match this account and roster', async () => {
	const requests = replies(
		Response.json({ ...allowed, actor: other }),
		Response.json({ ...allowed, world: other }),
		Response.json({ ...allowed, revision: 'none' }),
		Response.json(initial),
		Response.json({ ...allowed, rosterRevision: '3jzfcijpj2z2d' }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	await render(ShareMembership, scope);

	for (let i = 0; i < 3; i++) {
		await check.click();
		await expect.element(page.getByRole('alert')).toBeVisible();
		await expect.element(withdraw).not.toBeInTheDocument();
	}

	await check.click();
	await allow.click();
	await expect.element(retry).toBeVisible();
	await expect.element(withdraw).not.toBeInTheDocument();
	await retry.click();
	await expect.element(retry).not.toBeInTheDocument();
	await expect.element(allow).not.toBeInTheDocument();
	expect(requests).toEqual([status, status, status, status, accept, requests[4]]);
});

// Returning to the same DID pair must not make a late response from the hidden visit actionable.
it('clears decisions on hide, account change and World switch without checking automatically', async () => {
	const screen = await render(ShareMembership, scope);
	const pending = Promise.withResolvers<Response>();
	let signal: AbortSignal | undefined;
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		signal = init.signal ?? undefined;

		return pending.promise;
	});
	await check.click();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent?.trim()).toBe('');
	expect(signal?.aborted).toBe(true);
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	const player = { did: actor, handle: 'player.test' };
	const requests = replies(Response.json(initial), Response.json(allowed));
	notifyAccounts([{ did: other, handle: 'other.test' }, player]);
	await expect.element(check).not.toBeInTheDocument();
	notifyAccounts([player]);
	await check.click();
	await expect.element(allow).toBeVisible();
	pending.resolve(Response.json(allowed));
	await screen.rerender({ world: other });
	await expect.element(withdraw).not.toBeInTheDocument();
	await expect.element(allow).not.toBeInTheDocument();
	await screen.rerender(scope);
	await check.click();
	await expect.element(withdraw).toBeVisible();
	window.dispatchEvent(new Event('motet:changing-account'));
	expect(screen.container.textContent?.trim()).toBe('');
	expect(requests).toEqual([status, status]);
});

// Archiving blocks new agreements, not withdrawal. Refreshing membership must hide both actions.
it('allows withdrawal in an archived World but never grants from a disabled view', async () => {
	const requests = replies(Response.json(allowed), Response.json(withdrawn));
	const screen = await render(ShareMembership, { ...scope, archived: true });
	await check.click();
	await withdraw.click();
	await expect.element(page.getByRole('status')).toHaveTextContent(/haven’t allowed/);
	await expect.element(allow).not.toBeInTheDocument();
	await screen.rerender({ disabled: true });
	await expect.element(page.getByRole('status')).not.toBeInTheDocument();
	await expect.element(check).toBeDisabled();
	await screen.rerender({ archived: false, disabled: false });
	await expect.element(allow).not.toBeInTheDocument();
	expect(requests).toEqual([status, revoke]);
});
