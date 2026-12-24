import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import Profile from './Profile.svelte';

const author = 'did:plc:abcdefghijklmnopqrstuvwx';

afterEach(() => {
	vi.unstubAllGlobals();
});

// A switched cookie must not populate the previous player's form or issue a write.
it('refuses another account’s profile instead of opening a new blank edit', async () => {
	vi.stubGlobal('fetch', async () =>
		Response.json({ author: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', displayName: 'Mira', cid: 'other' })
	);
	const form = await render(Profile, { author });
	await expect.element(form.getByRole('alert')).toBeVisible();
	await expect.element(form.getByRole('textbox', { name: 'Display name' })).not.toBeInTheDocument();
});

// Saving again after the first publish must pin its receipt, not create again or silently use a stale version.
it('pins each save and keeps the unsaved draft and switch guard after a conflict', async () => {
	const writes: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		if (init.method !== 'POST') return Response.json({ author });
		writes.push(String(init.body));

		if (writes.length === 1)
			return Response.json({ author, cid: 'first', displayName: 'Mae', description: 'Navigator' });

		return Response.json({ error: 'ProfileConflict' }, { status: 409 });
	});
	const form = await render(Profile, { author });
	const save = form.getByRole('button', { name: 'Save profile' });
	const bio = form.getByRole('textbox', { name: 'About you' });

	const switchAccount = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	await form.getByRole('textbox', { name: 'Display name' }).fill('Mae');
	await bio.fill('Navigator');
	expect(switchAccount()).toBe(false);
	expect(writes).toHaveLength(0);
	await save.click();
	await expect.element(form.getByText('Profile saved.', { exact: false })).toBeVisible();
	expect(switchAccount()).toBe(true);
	await bio.fill('');
	await form.getByRole('textbox', { name: 'Pronouns' }).fill('she/her');
	await save.click();
	await expect.element(form.getByRole('alert')).toBeVisible();
	await expect.element(save).toBeDisabled();
	await form.getByRole('button', { name: 'Reload profile' }).click();
	await expect.element(bio).toHaveValue('');
	await expect.element(form.getByRole('textbox', { name: 'Pronouns' })).toHaveValue('she/her');
	expect(switchAccount()).toBe(false);
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ author, displayName: 'Mae', description: 'Navigator' },
		{ author, cid: 'first', displayName: 'Mae', pronouns: 'she/her' }
	]);
});

// Editing a name must not republish a partial language list from another client.
it('preserves unlisted languages and only clears them on request', async () => {
	const writes: string[] = [];
	const profile = { author, cid: 'first', displayName: 'Mae', languages: ['cy'] };

	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		if (init.method !== 'POST') return Response.json(profile);
		writes.push(String(init.body));

		if (writes.length === 1)
			return Response.json({ ...profile, cid: 'second', displayName: 'Mira' });

		return Response.json({ author, cid: 'third', displayName: 'Mira' });
	});
	const form = await render(Profile, { author });
	const save = form.getByRole('button', { name: 'Save profile' });
	await form.getByRole('textbox', { name: 'Display name' }).fill('Mira');
	await save.click();
	await form.getByRole('button', { name: 'Remove cy' }).click();
	await save.click();
	await expect.element(form.getByText('Profile saved.', { exact: false })).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ author, cid: 'first', displayName: 'Mira' },
		{ author, cid: 'second', displayName: 'Mira', languages: [] }
	]);
});
