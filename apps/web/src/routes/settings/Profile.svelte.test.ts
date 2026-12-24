import { page } from '$app/state';
import { SvelteURL } from 'svelte/reactivity';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import Settings from './+page.svelte';
import Profile from './Profile.svelte';

const author = 'did:plc:abcdefghijklmnopqrstuvwx';

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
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
	const profile = { author, cid: 'first', displayName: 'Mae', languages: ['cy-GB'] };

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
	await form.getByRole('button', { name: 'Remove cy-GB' }).click();
	await save.click();
	await expect.element(form.getByText('Profile saved.', { exact: false })).toBeVisible();
	expect(writes.map((body) => JSON.parse(body))).toEqual([
		{ author, cid: 'first', displayName: 'Mira' },
		{ author, cid: 'second', displayName: 'Mira', languages: [] }
	]);
});

// A fragment change must not strand the saved version if deletion commits late or its reply
// is lost. Replacing a dirty form would lose the player’s only copy of their edits.
it.each([
	'clean',
	'edited',
	'wrong receipt',
	'late',
	'late edited',
	'lost reply',
	'lost edited',
	'switched account'
])('keeps Profile consistent with deletion under Your data (%s)', async (state) => {
	const url = new SvelteURL('/settings#profile', location.origin);
	vi.spyOn(page, 'url', 'get').mockReturnValue(url);
	const collection = 'at.motet.pilot.profile';
	const uri = `at://${author}/${collection}/self`;
	const record = { uri, cid: 'first', value: { $type: collection, displayName: 'Mae' } };
	const other = { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'other.example' };
	const edited = state.endsWith('edited');
	const delayed = !['clean', 'edited', 'wrong receipt'].includes(state);
	const pending = Promise.withResolvers<Response>();
	const writes: string[] = [];
	const reads: string[] = [];
	let deletes = 0;
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		const actor = new Headers(init.headers).get('X-Motet-Account');

		if (init.cache !== 'no-store') return Response.error();

		if (path.endsWith('.getProfile') && actor === other.did) {
			reads.push(actor);

			return Response.json({ author: actor, cid: 'second', displayName: 'Mira' });
		}

		if (actor !== author) return Response.error();

		if (path.endsWith('.getProfile')) {
			reads.push(actor);

			if (writes.length && state === 'wrong receipt')
				return Response.json({ author, cid: 'first', displayName: 'Mae' });

			return Response.json({ author });
		}

		if (path.endsWith('.updateProfile')) {
			writes.push(String(init.body));

			return Response.json({ author, cid: 'first', displayName: 'Mae' });
		}

		if (path.endsWith('.removeAccountRecord')) {
			deletes++;

			if (delayed) return pending.promise;

			return Response.json({
				uri: state === 'wrong receipt' ? uri.replace(author, 'did:plc:other') : uri,
				cid: 'first'
			});
		}

		return Response.json({ records: [record] });
	});
	const session = { did: author, handle: 'mae.example' };

	const data = { session, canManageInvites: false, playerDomain: null, memberPlayEnabled: false };
	const screen = await render(Settings, { params: {}, data });

	const name = screen.getByRole('textbox', { name: 'Display name' });
	const link = screen.getByRole('link', { name: 'View public profile' });
	const saved = screen.getByText('Profile saved.', { exact: false });
	const save = screen.getByRole('button', { name: 'Save profile' });
	await name.fill('Mae');
	await save.click();
	await expect.element(saved).toBeVisible();

	const savedLink = link.element();
	const savedStatus = saved.element();
	const saveButton = save.element();

	if (edited) await name.fill('Mae West');

	url.hash = '#data';
	await screen.getByRole('combobox', { name: 'Record type' }).selectOptions(collection);
	await screen.getByRole('button', { name: 'View public records' }).click();
	await screen.getByRole('button', { name: 'Review record 1' }).click();
	await screen.getByRole('checkbox').click();
	await screen.getByRole('button', { name: 'Delete permanently' }).click();

	if (delayed) {
		url.hash = '#profile';
		await expect.element(screen.getByText('Checking your profile…')).toBeVisible();
		await expect.element(savedLink).not.toBeVisible();
		await expect.element(savedStatus).not.toBeVisible();
		await expect.element(saveButton).not.toBeVisible();

		if (state === 'switched account') {
			await screen.rerender({ data: { ...data, session: other } });
			await expect.element(name).toHaveValue('Mira');
			await name.fill('Mira West');
		}

		pending.resolve(
			state.startsWith('lost') ? Response.error() : Response.json({ uri, cid: 'first' })
		);
	} else {
		if (state === 'wrong receipt') await expect.element(screen.getByRole('alert')).toBeVisible();
		else await expect.element(screen.getByText(/no longer has this record/)).toBeVisible();

		url.hash = '#profile';
	}

	await expect.element(name).toBeVisible();
	expect(writes).toHaveLength(1);
	expect(deletes).toBe(1);

	if (state === 'switched account') {
		await expect.element(name).toHaveValue('Mira West');
		await expect.element(save).toBeEnabled();
		expect(reads).toEqual([author, other.did]);

		return;
	}

	expect(reads).toEqual(edited ? [author] : [author, author]);

	if (state === 'wrong receipt') {
		await expect.element(name).toHaveValue('Mae');
		await expect.element(saved).toBeVisible();
		await expect.element(link).toBeVisible();

		return;
	}

	await expect.element(link).not.toBeInTheDocument();
	await expect.element(saved).not.toBeInTheDocument();

	if (edited) {
		await expect
			.element(screen.getByRole('alert'))
			.toHaveTextContent(
				state === 'lost edited' ? 'Could not confirm deletion' : 'Profile deleted'
			);
		await expect.element(name).toHaveValue('Mae West');
		await expect.element(save).toBeDisabled();
		vi.stubGlobal('confirm', () => false);
		await screen.getByRole('button', { name: 'Reload profile' }).click();
		await expect.element(name).toHaveValue('Mae West');
	} else {
		await expect.element(name).toHaveValue('');
		await name.fill('Mae');
		await save.click();
		await expect.element(saved).toBeVisible();
		expect(JSON.parse(writes[1])).toEqual({ author, displayName: 'Mae' });
	}
});
