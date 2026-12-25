import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import DeleteWorld from './DeleteWorld.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';

afterEach(() => {
	vi.unstubAllGlobals();
});

// One stray click or Enter must not delete a World, and a lost reply must not
// look like success or trap the owner without a retry.
it('needs the exact name, then retries after a lost reply', async () => {
	const requests = replies(Response.error(), Response.json({ world }));
	const ondeleted = vi.fn();
	const screen = await render(DeleteWorld, { world, actor, name: 'Harbour', ondeleted });
	await screen.getByRole('button', { name: 'Delete World' }).click();
	const confirm = screen.getByRole('button', { name: 'Delete for good' });
	await expect.element(confirm).toBeDisabled();
	await screen.getByRole('textbox').fill('harbour');
	await expect.element(confirm).toBeDisabled();
	await screen.getByRole('textbox').fill('Harbour');
	await confirm.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/couldn’t confirm/);
	expect(ondeleted).not.toHaveBeenCalled();
	await confirm.click();
	await expect.poll(() => ondeleted.mock.calls.length).toBe(1);
	expect(requests).toEqual([
		{ world, actor },
		{ world, actor }
	]);
});

// Sessions from before this permission existed must get a way forward.
it('offers renewal when the session cannot delete Worlds yet', async () => {
	replies(Response.json({ error: 'OAuthSessionRequired', message: '' }, { status: 403 }));
	const ondeleted = vi.fn();
	const screen = await render(DeleteWorld, { world, actor, name: 'Harbour', ondeleted });
	await screen.getByRole('button', { name: 'Delete World' }).click();
	await screen.getByRole('textbox').fill('Harbour');
	await screen.getByRole('button', { name: 'Delete for good' }).click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	expect(ondeleted).not.toHaveBeenCalled();
});
