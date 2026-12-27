import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Membership from './Membership.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const member = 'did:plc:cccccccccccccccccccccccc';

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// Only a missing grant can prompt for consent. A World refusal is final, even with the same HTTP status.
it('offers renewal only for the missing grant and drops stale member actions', async () => {
	const requests = replies(
		Response.json({ status: 'invited', revision: 'original' }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(Membership, { world, actor });
	const accept = screen.getByRole('button', { name: 'Accept invitation' });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	await accept.click();
	await expect.element(renew).toBeVisible();
	await expect.element(accept).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Retry change' }))
		.not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(renew).not.toBeInTheDocument();
	expect(requests.at(-1)).toEqual({ actor, world, action: 'status' });
});

// A slow provider must not pull a player into the previous account's consent after a switch.
it('respects unsaved changes and abandons a pending renewal when changing accounts', async () => {
	const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const screen = await render(Membership, { world, actor });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	window.addEventListener('motet:before-sign-out', (event) => event.preventDefault(), {
		once: true
	});
	await renew.click();
	expect(requests).toEqual([{ actor, world, action: 'status' }]);
	const pending = Promise.withResolvers<Response>();
	let signal: AbortSignal | null | undefined;
	vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) => {
		signal = init?.signal;

		return pending.promise;
	});
	await renew.click();
	window.dispatchEvent(new Event('motet:changing-account'));
	expect(signal?.aborted).toBe(true);
	pending.resolve(Response.error());
	await expect.element(renew).toBeEnabled();
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
});

// A reply begun before an archive cannot invite the player in. A later refresh can see a reopen.
it('waits for a fresh invitation check after an archive and never accepts on refresh', async () => {
	const pending = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => pending.promise);
	const screen = await render(Membership, { world, actor, archived: false });
	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking membership');
	await screen.rerender({ archived: true });
	pending.resolve(Response.json({ status: 'invited', revision: 'first' }));
	const accept = screen.getByRole('button', { name: 'Accept invitation' });
	await expect.element(screen.getByText(/This World is archived/)).toBeVisible();
	await expect.element(accept).not.toBeInTheDocument();

	const requests = replies(
		Response.json({ status: 'invited', revision: 'replacement' }),
		Response.json({ status: 'member' })
	);

	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(accept).toBeVisible();
	expect(requests).toEqual([{ actor, world, action: 'status' }]);
	await accept.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('You’re a member');
	expect(requests.at(-1)).toMatchObject({ action: 'accept', revision: 'replacement' });
});

// A declined invitation may have been replaced in another tab. Never act on its replacement automatically.
it('pins each decision to the displayed invitation and discards stale actions after conflict', async () => {
	const requests = replies(
		Response.json({ status: 'invited', revision: 'original' }),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ status: 'invited', revision: 'replacement' }),
		Response.json({ status: 'member' })
	);

	const screen = await render(Membership, { world, actor });
	const accept = screen.getByRole('button', { name: 'Accept invitation' });

	await screen.getByRole('button', { name: 'Decline invitation' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(accept).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Retry change' }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh membership' }).click();
	await expect.element(accept).toBeVisible();
	expect(requests).toEqual([
		{ world, actor, action: 'status' },
		{ world, actor, action: 'decline', revision: 'original', op: expect.any(String) },
		{ world, actor, action: 'status' }
	]);
	await accept.click();
	await expect.element(screen.getByText('You’re a member of this World.')).toBeVisible();
	expect(requests.at(-1)).toEqual({
		world,
		actor,
		action: 'accept',
		revision: 'replacement',
		op: expect.any(String)
	});
	await expect
		.element(screen.getByRole('button', { name: 'Invite player' }))
		.not.toBeInTheDocument();
});

// A misclick must not revoke access. A lost confirmation must not revoke a second membership on retry.
it('removes only after confirmation and preserves the exact operation after a lost reply', async () => {
	const requests = replies(
		Response.json({
			status: 'owner',
			invitations: [],
			members: [{ member, revision: 'original' }]
		}),
		Response.error(), // Roster labels unavailable.
		Response.json({ error: 'UpstreamFailure' }, { status: 503 }),
		Response.json({ status: 'owner', invitations: [], members: [] })
	);

	const screen = await render(Membership, { world, actor });
	const remove = screen.getByRole('button', { name: 'Remove member' });

	await remove.click();
	await screen.getByRole('button', { name: 'Keep member' }).click();
	await remove.click();
	expect(requests).not.toContainEqual(expect.objectContaining({ action: 'remove' }));
	await screen.getByRole('button', { name: 'Confirm removal' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(remove).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Retry change' }).click();
	await expect.element(screen.getByRole('button', { name: 'Invite player' })).toBeVisible();
	const removals = requests.filter((request) => 'action' in request && request.action === 'remove');
	expect(removals).toHaveLength(2);
	expect(removals[0]).toEqual({
		world,
		actor,
		member,
		action: 'remove',
		revision: 'original',
		op: expect.any(String)
	});
	expect(removals[1]).toEqual(removals[0]);
});

// Closing and reopening the same World reuses both DIDs. A late acceptance or
// transport error from the old view must not replace the new membership status.
it.each(['accepted', 'failed'])(
	'ignores a late %s join after leaving the view',
	async (outcome) => {
		replies(Response.json({ status: 'invited', revision: 'original' }));
		const statuses: string[] = [];
		const props = { world, actor, onstatus: (status: string) => statuses.push(status) };
		const previous = await render(Membership, props);
		const accept = previous.getByRole('button', { name: 'Accept invitation' });
		await expect.element(accept).toBeVisible();
		const pending = Promise.withResolvers<Response>();
		let signal: AbortSignal | null | undefined;
		vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) => {
			signal = init?.signal;

			return pending.promise;
		});
		await accept.click();
		await previous.unmount();
		expect(signal?.aborted).toBe(true);
		pending.resolve(
			outcome === 'accepted' ? Response.json({ status: 'member' }) : Response.error()
		);
		replies(Response.json({ status: 'outside' }));
		const current = await render(Membership, props);
		await expect.element(current.getByRole('status')).toHaveTextContent(/No invitation/);
		expect(statuses).toEqual(['invited', 'outside']);
	}
);

const roster = { status: 'owner', invitations: [], members: [] };
const hint = { did: member, handle: 'river.example' };

// A transferred handle must not silently switch a selected suggestion to another player.
it('checks the selected account before enabling an invitation and drops it on edit', async () => {
	const requests = replies(
		Response.json(roster),
		Response.json([hint]),
		Response.json([{ ...hint, did: 'did:plc:dddddddddddddddddddddddd' }]),
		Response.json([hint]),
		Response.json(roster)
	);

	const screen = await render(Membership, { world, actor });
	const field = screen.getByRole('combobox');
	const invite = screen.getByRole('button', { name: 'Invite player' });
	await field.fill('@riv');
	await expect.element(screen.getByRole('option')).toBeVisible();
	await userEvent.keyboard('{ArrowDown}{Enter}');
	await expect.element(screen.getByText(/account has changed/)).toBeVisible();
	await expect.element(invite).toBeDisabled();
	await screen.getByRole('button', { name: 'Check account' }).click();
	await expect.element(invite).toBeEnabled();
	await field.fill('r');
	await expect.element(invite).toBeDisabled();
	await field.fill(member);
	await invite.click();
	await expect.element(field).toHaveValue('');
	expect(requests).toEqual([
		{ world, actor, action: 'status' },
		{ action: 'suggest', query: 'riv' },
		{ action: 'resolve', query: hint.handle },
		{ action: 'resolve', query: hint.handle },
		{ action: 'invite', world, actor, member, op: expect.any(String) }
	]);
});

// A directory outage or miss must not send a private query to another service.
it('asks Bluesky only on request, then invites the verified DID without World data in search', async () => {
	const requests = replies(
		Response.json(roster),
		Response.json([]),
		Response.json([hint]),
		Response.json([hint]),
		Response.json({ ...roster, invitations: [{ member, revision: 'original' }] }),
		Response.json([hint])
	);

	const screen = await render(Membership, { world, actor });
	await screen.getByRole('combobox').fill('river');
	await expect.element(screen.getByText(/No suggestions/)).toBeVisible();
	expect(requests).toHaveLength(2);
	await screen.getByRole('button', { name: 'Search Bluesky' }).click();
	await screen.getByRole('option').click();
	await screen.getByRole('button', { name: 'Invite player' }).click();
	await expect.element(screen.getByText('@river.example', { exact: true })).toBeVisible();
	expect(requests.slice(1, 5)).toEqual([
		{ action: 'suggest', query: 'river' },
		{ action: 'bluesky', query: 'river' },
		{ action: 'resolve', query: hint.handle },
		{ action: 'invite', world, actor, member, op: expect.any(String) }
	]);
});

// A stray click must not end membership. A lost reply must not target a replacement membership.
it('leaves only after confirmation and retries against the original membership', async () => {
	const requests = replies(
		Response.json({ status: 'member', membersOnly: false, revision: 'original' }),
		Response.error(),
		Response.json({ status: 'outside' })
	);

	const screen = await render(Membership, { world, actor });
	const leave = screen.getByRole('button', { name: 'Leave World' });
	await leave.click();
	await expect
		.element(screen.getByRole('dialog'))
		.toHaveAccessibleDescription(/lose.*private character draft/);
	const stay = screen.getByRole('button', { name: 'Stay in World' });
	await expect.element(stay).toHaveFocus();
	await stay.click();
	await expect.element(leave).toHaveFocus();
	await leave.click();
	expect(requests).toEqual([{ action: 'status', world, actor }]);
	await screen.getByRole('button', { name: 'Confirm leaving' }).click();
	await screen.getByRole('button', { name: 'Retry change' }).click();
	await expect.element(screen.getByText('You left this World.')).toBeVisible();
	expect(requests[1]).toEqual({
		world,
		actor,
		action: 'leave',
		revision: 'original',
		op: expect.any(String)
	});
	expect(requests[2]).toEqual(requests[1]);
});

function hideTab() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));

	return () => {
		hidden.mockRestore();
		document.dispatchEvent(new Event('visibilitychange'));
	};
}

const portal = { actor, world, privatePortal: true };
const statusRequest = { world, actor, action: 'status' };

async function renderPortal() {
	const statuses: string[] = [];

	const screen = await render(Membership, {
		...portal,
		disabled: false,
		onstatus: (status: string) => statuses.push(status)
	});

	return { screen, statuses };
}

// A recheck during scene setup could close the editor. A disabled roster must still disappear on hide.
it('conceals the roster and invite target until setup ends and the owner is checked again', async () => {
	const invitee = 'did:web:invitee.example';
	replies(
		Response.json({
			status: 'owner',
			membersOnly: true,
			members: [{ member, revision: 'original' }],
			invitations: [{ member: invitee, revision: 'pending' }]
		}),
		Response.json([hint])
	);
	const { screen, statuses } = await renderPortal();

	await expect.element(screen.getByText('@river.example')).toBeVisible();
	await screen.getByRole('combobox').fill('did:web:target.example');
	await screen.getByRole('button', { name: 'Remove member' }).click();
	await screen.rerender({ disabled: true });
	const pending = Promise.withResolvers<Response>();
	const requests: Request[] = [];
	vi.stubGlobal('fetch', (url: string, init: RequestInit) => {
		requests.push(new Request(new URL(url, location.origin), init));

		return pending.promise;
	});
	const show = hideTab();
	expect(screen.container.querySelector('input')).toBeNull();

	for (const value of [actor, world, member, invitee, hint.handle]) {
		expect(screen.container.innerHTML).not.toContain(value);
	}

	show();
	await new Promise<number>(requestAnimationFrame);
	expect(requests).toHaveLength(0);
	expect(statuses).toEqual(['owner']);
	await screen.rerender({ disabled: false });
	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking membership');
	expect(screen.container.innerHTML).not.toContain(world);
	expect(screen.container.innerHTML).not.toContain(member);
	expect(requests).toHaveLength(1);
	expect(requests[0].headers.get('X-Motet-Account')).toBe(actor);
	expect(await requests[0].json()).toEqual(statusRequest);
	pending.resolve(Response.json({ ...roster, membersOnly: true }));
	await expect.element(screen.getByRole('combobox')).toHaveValue('');
	await expect.element(screen.getByRole('button', { name: 'Invite player' })).toBeDisabled();
	expect(screen.container.innerHTML).not.toContain(invitee);
	expect(statuses).toEqual(['owner', 'owner']);
});

// The World may have committed the leave before the browser stopped waiting for it.
it('dismisses the leave dialog on hide and clears parent access after a lost leave reply', async () => {
	const original = { status: 'member', revision: 'original', membersOnly: true };
	replies(Response.json(original), Response.json(original));
	const { screen, statuses } = await renderPortal();

	const leave = screen.getByRole('button', { name: 'Leave World' });
	await leave.click();
	const show = hideTab();
	expect(screen.container.querySelector('dialog')).toBeNull();
	show();
	await expect.element(leave).toBeEnabled();
	expect(screen.container.querySelector('dialog[open]')).toBeNull();
	const pending = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => pending.promise);
	await leave.click();
	await screen.getByRole('button', { name: 'Confirm leaving' }).click();
	const resume = hideTab();
	const requests = replies(Response.json({ status: 'outside' }));
	resume();
	await expect.element(leave).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'Refresh membership' })).toBeEnabled();
	pending.resolve(Response.error());
	await new Promise<number>(requestAnimationFrame);
	expect(statuses).toEqual(['member', 'member', 'outside']);
	expect(requests).toEqual([statusRequest]);
	await expect
		.element(screen.getByRole('button', { name: 'Retry change' }))
		.not.toBeInTheDocument();
});

// Neither a failed return check nor a replacement membership can silently retarget an uncertain leave.
it('allows only the exact interrupted change after a successful visible check', async () => {
	const original = { status: 'member', revision: 'original', membersOnly: true };

	const requests = replies(
		Response.json(original),
		Response.error(),
		Response.error(),
		Response.json({ ...original, revision: 'replacement' }),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ ...original, revision: 'replacement' })
	);

	const screen = await render(Membership, portal);
	const leave = screen.getByRole('button', { name: 'Leave World' });
	const retry = screen.getByRole('button', { name: 'Retry change' });
	const refresh = screen.getByRole('button', { name: 'Refresh membership' });
	await leave.click();
	await screen.getByRole('button', { name: 'Confirm leaving' }).click();
	await expect.element(retry).toBeEnabled();
	const show = hideTab();
	show();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/check membership/);
	await expect.element(retry).not.toBeInTheDocument();
	expect(screen.container.innerHTML).not.toContain(actor);
	await refresh.click();
	await expect.element(retry).toBeEnabled();
	await expect.element(leave).not.toBeInTheDocument();
	expect(requests).toEqual([
		statusRequest,
		{ world, actor, action: 'leave', revision: 'original', op: expect.any(String) },
		statusRequest,
		statusRequest
	]);
	await retry.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/may have changed/);
	expect(requests.at(-1)).toEqual(requests[1]);
	await expect.element(retry).not.toBeInTheDocument();
	await refresh.click();
	await expect.element(leave).toBeEnabled();
});

// A slow owner response can arrive after the account guard locked the tab.
it('never restores a stale account’s roster on return or on a late success', async () => {
	const pending = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => pending.promise);
	const { screen, statuses } = await renderPortal();

	await expect.element(screen.getByRole('status')).toHaveTextContent('Checking membership');
	const show = hideTab();
	window.dispatchEvent(new Event('motet:stale-account'));
	const requests = replies(Response.json(roster));
	show();
	pending.resolve(Response.json(roster));
	await new Promise<number>(requestAnimationFrame);
	expect(requests).toEqual([]);
	expect(statuses).toEqual([]);
	expect(screen.container.innerHTML).not.toContain(actor);
	expect(screen.container.querySelector('input')).toBeNull();
});
