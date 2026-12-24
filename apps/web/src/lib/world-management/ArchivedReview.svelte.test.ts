import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import Membership from '#lib/components/Membership.svelte';
import Applications from './Applications.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const member = 'did:plc:cccccccccccccccccccccccc';

afterEach(() => vi.unstubAllGlobals());

// A fresh review response can see an archive before the public page catches up.
// Closing intake alone would leave the reviewer able to solicit more answers.
it('keeps the submitted application readable without offering to approve or request changes', async () => {
	const application = {
		member,
		version: 'v1',
		revision: 'form',
		status: 'pending',
		fields: [{ id: 'name', kind: 'short', label: 'Character name', required: true }],
		answers: [{ id: 'name', value: ['Elian'] }],
		updatedAt: '2026-01-03T08:00:00Z'
	};

	const queue = {
		world,
		revision: 'form',
		member: true,
		closed: true,
		joinPolicy: 'approval',
		details: { displayName: 'Reach', joinPolicy: 'approval', config: { archived: true } },
		applications: [application]
	};

	const calls = replies(Response.json(queue), Response.json({ ...queue, applications: [] }));
	const screen = await render(Applications, { world, actor });
	const decline = screen.getByRole('button', { name: 'Decline' });
	await expect.element(decline).toBeVisible();
	await expect.element(screen.getByRole('button', { name: /Elian/ })).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Approve' })).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Ask for changes' }))
		.not.toBeInTheDocument();
	await decline.click();
	await screen.getByRole('button', { name: 'Confirm decline' }).click();
	await expect
		.poll(() => calls.at(-1))
		.toMatchObject({ world, actor, action: 'decline', member, version: 'v1' });
});

// A pending invitation is still revocable. It does not become an admission when
// an old World page loads a more recent, archived membership response.
it('allows a player to decline an invitation but not join an archived World', async () => {
	const calls = replies(
		Response.json({ status: 'invited', revision: 'first', archived: true }),
		Response.json({ status: 'outside' })
	);

	const screen = await render(Membership, { world, actor });
	const decline = screen.getByRole('button', { name: 'Decline invitation' });
	await expect.element(decline).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Accept invitation' }))
		.not.toBeInTheDocument();
	await decline.click();
	await expect
		.poll(() => calls.at(-1))
		.toMatchObject({ world, actor, action: 'decline', revision: 'first' });
});
