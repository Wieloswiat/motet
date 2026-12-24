import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { forgetAttempt, keepAttempt, storedAttempt } from '#lib/world-creation/attempt.js';
import NewWorld from './+page.svelte';
import type { PageProps } from './$types';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

function props(permission: { canManageWorlds?: boolean }): PageProps {
	return {
		params: {},
		form: null,
		data: {
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: true,
			session: { did: actor, handle: 'owner.example', ...permission },
			worldHandleDomain: 'worlds.example',
			membersCapability: 'available',
			memberPlay: 'off'
		}
	};
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// An old grant can create a World but not save its settings. Ask before the
// owner fills in anything, and open the provider only when they choose to.
it('asks for a missing permission before setup and renews only on request', async () => {
	const sent: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		sent.push({ path: input, ...Object.fromEntries(await request.formData()) });

		return new Response(null, { status: 409 });
	});
	const screen = await render(NewWorld, props({ canManageWorlds: false }));
	const update = screen.getByRole('button', { name: 'Update permissions' });
	await expect.element(update).toBeVisible();
	await expect.element(screen.getByRole('textbox', { name: 'World name' })).not.toBeInTheDocument();
	expect(sent).toEqual([]);
	await update.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(sent).toEqual([
		{ path: '/oauth/sign-in', identifier: actor, renew: 'true', returnTo: location.pathname }
	]);
});

// An older AppView omits the field. Treating that as a refusal would block
// every owner, and a later answer must not discard a form already in use.
it.each([{}, { canManageWorlds: true }])(
	'keeps setup open unless permission was missing at the start (%o)',
	async (permission) => {
		const screen = await render(NewWorld, props(permission));
		const name = screen.getByRole('textbox', { name: 'World name' });
		await name.fill('Ember');
		await screen.rerender(props({ canManageWorlds: false }));
		await expect.element(name).toHaveValue('Ember');
		await expect
			.element(screen.getByRole('button', { name: 'Update permissions' }))
			.not.toBeInTheDocument();
	}
);

// Members-only setup asks for its own approval, so the public check must not block it.
it('leaves members-only setup available without the public settings permission', async () => {
	const screen = await render(NewWorld, props({ canManageWorlds: false }));
	await screen.getByRole('button', { name: 'Set up for World members' }).click();
	await expect
		.element(screen.getByRole('button', { name: 'Continue with World members' }))
		.toBeEnabled();
	await screen.getByRole('radio', { name: 'Anyone' }).click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
});

// A stored request may already have created a World. Its owner must be able to check it first.
it('resumes a pending members-only request instead of asking for permission', async () => {
	const attempt = crypto.randomUUID();
	keepAttempt(actor, attempt);
	vi.stubGlobal('fetch', async () => Response.json({ attempt, phase: 'finishing' }));

	try {
		const screen = await render(NewWorld, props({ canManageWorlds: false }));
		await expect.element(screen.getByRole('button', { name: 'Retry creation' })).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Update permissions' }))
			.not.toBeInTheDocument();
		expect(storedAttempt(actor)).toBe(attempt);
	} finally {
		forgetAttempt(actor, attempt);
	}
});
