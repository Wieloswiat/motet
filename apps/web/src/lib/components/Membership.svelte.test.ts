import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Membership from './Membership.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const member = 'did:plc:cccccccccccccccccccccccc';

afterEach(() => {
	vi.unstubAllGlobals();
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
		Response.json({ error: 'UpstreamFailure' }, { status: 503 }),
		Response.json({ status: 'owner', invitations: [], members: [] })
	);

	const screen = await render(Membership, { world, actor });
	const remove = screen.getByRole('button', { name: 'Remove member' });

	await remove.click();
	await screen.getByRole('button', { name: 'Keep member' }).click();
	await remove.click();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Confirm removal' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(remove).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Retry change' }).click();
	await expect.element(screen.getByRole('button', { name: 'Invite player' })).toBeVisible();
	expect(requests).toHaveLength(3);
	expect(requests[1]).toEqual({
		world,
		actor,
		member,
		action: 'remove',
		revision: 'original',
		op: expect.any(String)
	});
	expect(requests[2]).toEqual(requests[1]);
});
