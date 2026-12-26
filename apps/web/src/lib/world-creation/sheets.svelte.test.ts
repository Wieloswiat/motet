import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import StartWorld from '#lib/screens/StartWorld.svelte';
import { forgetAttempt, keepAttempt } from './attempt.js';
import '../../app.css';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

const setup = {
	actor,
	worldHandleDomain: 'worlds.example',
	membersCapability: 'available',
	memberPlay: 'available'
} as const;

afterEach(() => {
	vi.unstubAllGlobals();
});

// A cloned question can later diverge from its destination. Don't reserve a
// World with an unusable sheet or discard the corrected mapping on failure.
it('checks copied answers before review and keeps the sheet after a refused reservation', async () => {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(await request.json());

		return Response.json({ error: 'InvalidRequest' }, { status: 400 });
	});

	const screen = await render(StartWorld, setup);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const review = button('Step 5: Review');
	await screen.getByLabelText('World name').fill('Ember');
	await button('Step 4: People').click();
	await screen.getByRole('radio', { name: /Applications/ }).click();
	await screen.getByText('Character sheet', { exact: true }).click();
	const copy = screen.getByRole('combobox', { name: 'Copy Character pitch to' });
	await copy.selectOptions(copy.getByRole('option', { name: 'New sheet field' }));
	const sheet = screen.getByRole('region', { name: 'Character sheet' });
	await sheet.getByRole('button', { name: /Character pitch/ }).click();
	await screen.getByLabelText('Field label').fill(' Backstory ');
	await screen.getByLabelText('Word limit').fill('1');
	await expect.element(review).toBeDisabled();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Character pitch/);
	await screen.getByLabelText('Word limit').fill('600');
	const id = copy.getByRole('option', { name: 'Backstory' }).element().getAttribute('value');
	expect(id).toBeTruthy();
	await review.click();
	await expect.element(screen.getByText(/Character pitch → Backstory/)).toBeVisible();
	expect(requests).toEqual([]);
	await button('Continue to World key').click();
	await button('Edit details').click();
	await review.click();
	await button('Change player draft').click();
	await expect.element(copy).toHaveValue(id);
	await copy.selectOptions(copy.getByRole('option', { name: 'Don’t copy' }));
	await review.click();
	await expect.element(screen.getByText('Character name → Name', { exact: true })).toBeVisible();
	expect(requests).toHaveLength(1);
	expect(requests[0]).not.toHaveProperty('config');
});

// A creation receipt is not ongoing owner permission. A mismatched audience
// must not reveal settings, even if the earlier member check succeeded.
it('rechecks the private audience before showing sheet fields and clears them on account change', async () => {
	const attempt = crypto.randomUUID();
	const did = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const world = { did, handle: 'ember.worlds.example', sceneRead: 'membersOnly' };
	let membersOnly = false;
	keepAttempt(actor, attempt);
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);

		if (request.method === 'GET') return Response.json({ attempt, phase: 'created', world });

		if (input.endsWith('.reenterMembersWorld'))
			return Response.json({ ...world, access: 'member' });

		const body = await request.json();

		if (
			request.headers.get('X-Motet-Account') !== actor ||
			body.actor !== actor ||
			body.world !== did ||
			body.action !== 'get'
		)
			return Response.error();

		return Response.json({
			world: did,
			public: !membersOnly,
			membersOnly,
			revision: 'first',
			details: {
				displayName: 'Ember',
				joinPolicy: 'invite',
				config: {
					sheetFields: [{ id: 'crew', label: 'Secret crew', kind: 'short', required: false }]
				}
			}
		});
	});

	try {
		const screen = await render(StartWorld, setup);
		const edit = screen.getByRole('button', { name: 'Set up character sheet' });
		const field = screen.getByRole('button', { name: /Secret crew/ });
		await screen.getByRole('button', { name: 'Open World' }).click();
		await edit.click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(field).not.toBeInTheDocument();
		membersOnly = true;
		await screen.getByRole('button', { name: 'Back to World' }).click();
		await edit.click();
		await expect.element(field).toBeVisible();
		window.dispatchEvent(new Event('motet:stale-account'));
		expect(document.body.textContent).not.toContain('Secret crew');
		await expect.element(edit).not.toBeInTheDocument();
	} finally {
		forgetAttempt(actor, attempt);
	}
});
