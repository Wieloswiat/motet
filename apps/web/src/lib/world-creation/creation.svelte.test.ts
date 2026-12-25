import { encode } from '@ipld/dag-cbor';
import { base64url } from 'multiformats/bases/base64';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { didKey, exportBackup, generate } from '#lib/owner-key/index.js';
import '../../app.css';
import StartWorld from '#lib/screens/StartWorld.svelte';
import type { at_motet_pilot_manageworld as management } from '@motet/lexicons';
import { didOfSignedGenesis } from '#lib/plc/index.js';
import SetupPublish from './SetupPublish.svelte';
import {
	forgetAttempt,
	keepAttempt,
	pausedAttempts,
	restoreOlderAttempt,
	storedAttempt
} from './attempt.js';
import PendingBackup from './PendingBackup.svelte';
import WorldDetails from './WorldDetails.svelte';
import WorldLink from './WorldLink.svelte';
import { forgetDownload, pendingRotation, trackDownload } from './receipt.js';

const world = { did: 'did:plc:abcdefghijklmnopqrstuvwx', handle: 'ember.worlds.example' };
const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	forgetDownload(actor, world.did);
});

// Switching players in one tab must not resume or discard another player’s setup.
it('keeps each owner’s pending World separate across account switches', () => {
	const other = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const one = crypto.randomUUID();
	const two = crypto.randomUUID();

	try {
		keepAttempt(actor, one);
		expect(storedAttempt(other)).toBeNull();
		keepAttempt(other, two);
		forgetAttempt(actor, two);
		expect(storedAttempt(actor)).toBe(one);
		forgetAttempt(actor, one);
		expect(storedAttempt(other)).toBe(two);
	} finally {
		forgetAttempt(actor, one);
		forgetAttempt(other, two);
	}
});

// An older tab has no owner in its storage key. A refused check must leave the
// original receipt available for its owner and not make it the next player’s draft.
it('claims an older attempt only for the owner confirmed by AppView', async () => {
	const legacy = 'motet.membersWorldAttempt.v1';
	const other = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const attempt = crypto.randomUUID();
	sessionStorage.setItem(legacy, attempt);
	vi.stubGlobal('fetch', async (_: string, init: RequestInit) => {
		const did = new Headers(init.headers).get('X-Motet-Account');

		return did === actor
			? Response.json({ attempt, phase: 'staged' })
			: new Response(null, { status: 404 });
	});

	try {
		await expect(restoreOlderAttempt(other)).rejects.toThrow();
		expect(storedAttempt(other)).toBeNull();
		expect(storedAttempt(actor)).toBeNull();
		await restoreOlderAttempt(actor);
		expect(storedAttempt(actor)).toBe(attempt);
		expect(sessionStorage.getItem(legacy)).toBeNull();
	} finally {
		forgetAttempt(actor, attempt);
		sessionStorage.removeItem(legacy);
	}
});

// A pasted full handle must sign the same identity as a label. Editing
// the name afterwards must not silently overwrite the chosen handle.
it('accepts only a single label or a complete handle for the configured domain', async () => {
	const oncreate = vi.fn();

	const screen = await render(WorldDetails, {
		domain: 'worlds.example',
		button: 'Create',
		oncreate
	});

	const name = screen.getByRole('textbox', { name: 'World name' });
	const input = screen.getByRole('textbox', { name: 'World handle' });
	const submit = screen.getByRole('button', { name: 'Create' });

	await name.fill('Ember');
	await expect.element(input).toHaveValue('ember');
	await submit.click();
	await input.fill('@Ember.Worlds.Example');
	await name.fill('A new name');
	await submit.click();
	expect(oncreate.mock.calls).toEqual([
		[world.handle, 'Ember'],
		[world.handle, 'A new name']
	]);

	for (const value of ['ember.example', 'a.b.worlds.example', '-ember', 'a'.repeat(64)]) {
		await input.fill(value);
		await expect.element(submit).toBeDisabled();
	}
});

// A rejected reservation pins the private draft. Count characters, not UTF-16
// units, and enforce the byte limit even when combining marks form one character.
it('accepts World names only within both profile limits', async () => {
	const screen = await render(WorldDetails, {
		domain: 'worlds.example',
		button: 'Create',
		oncreate: vi.fn()
	});

	const name = screen.getByRole('textbox', { name: 'World name' });
	const submit = screen.getByRole('button', { name: 'Create' });
	await screen.getByRole('textbox', { name: 'World handle' }).fill('ember');
	await name.fill('e\u0301'.repeat(64));
	await expect.element(submit).toBeEnabled();
	await name.fill('x'.repeat(65));
	await expect.element(submit).toBeDisabled();
	await name.fill('é' + '\u0301'.repeat(319));
	await expect.element(submit).toBeEnabled();
	await name.fill('x' + '\u0301'.repeat(320));
	await expect.element(submit).toBeDisabled();
});

// A delayed projection or stale handle must not lose the receipt, route
// the owner to the wrong World, or require another creation attempt.
it('keeps the identity available until the exact World can open', async () => {
	let linked = false;
	let projected = false;
	vi.stubGlobal('fetch', async (input: string) => {
		const target = new URL(input, location.origin).searchParams.get('actor');

		if (target === world.handle && linked) return Response.json({ ...world, did: actor });

		if (target === world.did && projected)
			return Response.json({ ...world, handle: 'handle.invalid' });

		return new Response(null, { status: 404 });
	});
	const screen = await render(WorldLink, { world, nextSteps: true });
	const create = screen.getByRole('link', { name: 'Create a character' });
	const check = screen.getByRole('button', { name: 'Check again' });
	const link = screen.getByRole('link', { name: /Go to World/ });

	await expect.element(check).toBeVisible();
	await screen.getByText('World ID').click();
	await expect.element(screen.getByText(world.did)).toBeVisible();
	linked = true;
	await check.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent(/different World/);
	await expect.element(link).not.toBeInTheDocument();
	await expect.element(create).not.toBeInTheDocument();
	projected = true;
	await check.click();
	await expect.element(link).toHaveAttribute('href', `/w/${encodeURIComponent(world.did)}`);
	await expect
		.element(create)
		.toHaveAttribute('href', `/w/${encodeURIComponent(world.did)}/characters/new`);
});

// Blocked storage must not force the owner to leave the only page where
// another encrypted copy can be downloaded or the file can be checked.
it('checks the saved file on the receipt without a stored reminder', async () => {
	vi.stubGlobal('localStorage', undefined);
	const key = await generate();
	const rotationKey = await didKey(key.publicKey);
	const passphrase = 'local test only';
	const file = await exportBackup({ key, worldDid: world.did, passphrase, iterations: 1000 });

	const screen = await render(PendingBackup, {
		actor,
		world: world.did,
		handle: world.handle,
		key,
		rotationKey
	});

	await screen.getByText(/Setup incomplete/).click();
	const download = screen.getByRole('button', { name: 'Download another copy' });
	await expect.element(download).toBeEnabled();
	await screen
		.getByLabelText('Backup file')
		.upload(new File([file], 'key.json', { type: 'application/json' }));
	await screen.getByLabelText('Backup passphrase', { exact: true }).fill(passphrase);
	await screen.getByRole('button', { name: 'Verify backup' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Backup verified');
	await expect.element(download).not.toBeInTheDocument();
});

// A deferred reminder belongs to one owner and must survive a failed
// verification. Reading a valid file for a different key is not success.
it('clears only the original owner’s reminder after checking the matching key', async () => {
	const key = await generate();
	const rotation = await didKey(key.publicKey);
	const passphrase = 'local test only';
	const props = { worldDid: world.did, passphrase, iterations: 1000 };
	trackDownload(actor, world.did, rotation);
	expect(pendingRotation(world.did, world.did)).toBeNull();
	const screen = await render(PendingBackup, { actor, world: world.did });
	await screen.getByText(/Setup incomplete/).click();
	const file = screen.getByLabelText('Backup file');
	const verify = screen.getByRole('button', { name: 'Verify backup' });
	await screen.getByLabelText('Backup passphrase', { exact: true }).fill(passphrase);

	const other = await exportBackup({ ...props, key: await generate() });
	await file.upload(new File([other], 'other.json', { type: 'application/json' }));
	await verify.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(pendingRotation(actor, world.did)).toBe(rotation);

	const correct = await exportBackup({ ...props, key });
	await file.upload(new File([correct], 'key.json', { type: 'application/json' }));
	await verify.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Backup verified');
	expect(pendingRotation(actor, world.did)).toBeNull();
});

const setup = {
	actor,
	worldHandleDomain: 'worlds.example',
	membersCapability: 'available'
} as const;

function publicReservation(rotationKey: string, handle: string, expiresAt: number) {
	const tenorUrl = 'https://tenor.example';

	const operation = {
		type: 'plc_operation',
		prev: null,
		rotationKeys: [rotationKey],
		alsoKnownAs: [`at://${handle}`],
		verificationMethods: { atproto: rotationKey },
		services: { atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: tenorUrl } }
	};

	return Response.json({
		reservation: crypto.randomUUID(),
		expiresAt,
		tenorUrl,
		operation,
		signingBytes: base64url.baseEncode(encode(operation))
	});
}

async function savedPublicBackup() {
	const expiresAt = Math.floor(Date.now() / 1000) + 3600;
	const submissions: string[] = [];
	const reservations: string[] = [];
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
	vi.stubGlobal('localStorage', undefined);
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);

		if (input.endsWith('.finishWorld')) {
			submissions.push(await request.text());

			return Response.error();
		}

		const { rotationKey, handle } = await request.json();
		reservations.push(rotationKey);

		return publicReservation(rotationKey, handle, expiresAt);
	});

	const screen = await render(StartWorld, setup);
	await screen.getByRole('textbox', { name: 'World name' }).fill('Ember');
	await screen.getByRole('button', { name: 'Continue to World key' }).click();
	await screen.getByLabelText('Choose a backup passphrase').fill('local test only');
	await screen.getByRole('button', { name: 'Download World key' }).click();
	await screen.getByRole('checkbox').click();

	return { screen, reservations, submissions, expiresAt };
}

// Returning to an old tab must not publish the expired draft or silently replace its key.
it('returns to editable details when a public reservation expires before submission', async () => {
	const { screen, reservations, submissions, expiresAt } = await savedPublicBackup();
	const clock = vi.spyOn(Date, 'now').mockReturnValue(expiresAt * 1000);
	await screen.getByRole('button', { name: 'Create World' }).click();
	clock.mockRestore();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/expired/);
	await screen.getByRole('button', { name: 'Edit details' }).click();
	await expect.element(screen.getByRole('textbox', { name: 'World name' })).toHaveValue('Ember');
	expect(submissions).toHaveLength(0);
	expect(reservations).toHaveLength(1);
});

// A lost finish reply can mean PLC already accepted the World. Expiry cannot undo that.
it('retries the exact signed request past expiry after a lost reply', async () => {
	const { screen, submissions, expiresAt } = await savedPublicBackup();
	await screen.getByRole('button', { name: 'Create World' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	const clock = vi.spyOn(Date, 'now').mockReturnValue((expiresAt + 1) * 1000);
	await screen.getByRole('button', { name: 'Retry creation' }).click();
	clock.mockRestore();
	await expect.element(screen.getByRole('button', { name: 'Retry creation' })).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Edit details' }))
		.not.toBeInTheDocument();
	expect(submissions).toHaveLength(2);
	expect(submissions[1]).toBe(submissions[0]);
});

// A fresh login with the same DID cannot use the original session’s attempt.
// Returning to the wizard must not destroy its reference or submit a replacement.
it('sets aside an inaccessible setup and checks it again only on request', async () => {
	const attempt = crypto.randomUUID();
	const checks: string[] = [];
	keepAttempt(actor, attempt);
	vi.stubGlobal('fetch', (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		checks.push(`${request.method} ${request.url}`);

		return Promise.resolve(
			checks.length === 1
				? Response.json({ error: 'NotFound' }, { status: 404 })
				: Response.json({ attempt, phase: 'finishing' })
		);
	});

	try {
		const first = await render(StartWorld, setup);
		await first.getByRole('button', { name: 'Set aside and return to setup' }).click();
		await expect.element(first.getByRole('textbox', { name: 'World name' })).toBeVisible();
		expect(pausedAttempts(world.did)).toEqual([]);
		await first.unmount();
		const screen = await render(StartWorld, setup);
		await screen.getByRole('radio', { name: 'World members' }).click();
		await expect
			.element(screen.getByRole('button', { name: 'Continue with World members' }))
			.toBeEnabled();
		expect(checks).toHaveLength(1);
		await screen.getByRole('button', { name: 'Check saved request 1' }).click();
		await expect.element(screen.getByRole('button', { name: 'Retry creation' })).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Discard draft' }))
			.not.toBeInTheDocument();
		const status = `GET ${location.origin}/xrpc/at.motet.pilot.getMembersWorldAttempt?attempt=${attempt}`;
		expect(checks).toEqual([status, status]);
	} finally {
		forgetAttempt(actor, attempt);
	}
});

// Denying consent leaves a staged request. Only confirmed cancellation should free its slot.
it('lets an owner abandon a staged World but keeps its reference after a failed cancellation', async () => {
	const attempt = crypto.randomUUID();
	const changes: object[] = [];
	keepAttempt(actor, attempt);
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);

		if (request.method === 'GET') return Response.json({ attempt, phase: 'staged' });
		changes.push(await request.json());

		return changes.length === 1 ? Response.error() : Response.json({ attempt, phase: 'abandoned' });
	});

	try {
		const screen = await render(StartWorld, setup);
		const discard = screen.getByRole('button', { name: 'Discard draft' });
		await discard.click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		expect(storedAttempt(actor)).toBe(attempt);
		await discard.click();
		await expect.element(screen.getByRole('radio', { name: 'Anyone' })).toBeChecked();
		expect(storedAttempt(actor)).toBeNull();
		expect(changes).toEqual([
			{ action: 'cancel', attempt },
			{ action: 'cancel', attempt }
		]);
	} finally {
		forgetAttempt(actor, attempt);
	}
});

// The review step must retain each editor's draft without reserving or publishing.
it('keeps table, theme and recruiting edits local through review', async () => {
	const network = vi.fn();
	vi.stubGlobal('fetch', network);
	const screen = await render(StartWorld, setup);
	const form = screen.getByRole('region', { name: 'World details' });
	await form.getByLabelText('World name').fill('Ember');
	await form.getByLabelText('In a few lines').fill('A public story.');
	await form.getByRole('button', { name: /Table/ }).click();
	await form.getByRole('button', { name: 'Mystery' }).click();
	await form.getByRole('button', { name: 'Look', exact: true }).click();
	await form.getByRole('radio', { name: 'Fantasy' }).click();
	await form.getByRole('button', { name: 'People' }).click();
	await form.getByRole('radio', { name: /Applications/ }).click();
	await form.getByLabelText('Public notice').fill('Two players');
	await form.getByRole('button', { name: 'Review', exact: true }).click();
	await expect.element(form.getByText('Two players')).toBeVisible();
	await expect.element(form.getByText('Fantasy', { exact: true })).toBeVisible();
	await expect.element(form.getByText('Mystery', { exact: true })).toBeVisible();
	await expect.element(form.getByText('Applications', { exact: true })).toBeVisible();
	expect(network).not.toHaveBeenCalled();
});

async function editPace() {
	const screen = await render(StartWorld, setup);
	const form = screen.getByRole('region', { name: 'World details' });
	const pace = form.getByRole('group', { name: 'Posting pace' });
	const table = screen.getByRole('button', { name: 'Step 2: Table' });
	await form.getByLabelText('World name').fill('Ember');
	await table.click();

	return {
		form,
		table,
		review: screen.getByRole('button', { name: 'Step 5: Review' }),
		custom: pace.getByRole('button', { name: 'Custom' }),
		weekly: pace.getByRole('button', { name: 'Weekly' }),
		input: pace.getByRole('textbox')
	};
}

// Exploring Custom must not discard a preset or restore it after a deliberate edit.
it('restores a preset only when the owner closes Custom without typing', async () => {
	const { form, weekly, custom, input, review } = await editPace();
	await weekly.click();
	await expect.element(input).not.toBeInTheDocument();
	await custom.click();
	await custom.click();
	await expect.element(weekly).toHaveAttribute('aria-pressed', 'true');
	await custom.click();
	await input.fill('On weekends');
	await custom.click();
	await review.click();
	await expect.element(form.getByRole('button', { name: 'Change pace' })).not.toBeInTheDocument();
});

// Leaving Table must not turn a custom draft into a preset or forget it behind one.
it('keeps custom pace drafts across steps and only reviews the selected pace', async () => {
	const { form, table, weekly, custom, input, review } = await editPace();
	await custom.click();
	await input.fill('Daily');
	await review.click();
	await table.click();
	await expect.element(input).toHaveValue('Daily');
	await weekly.click();
	await review.click();
	await expect.element(form.getByText('Weekly')).toBeVisible();
	await table.click();
	await custom.click();
	await expect.element(input).toHaveValue('Daily');
});

// A lost settings reply must not publish the World twice or let a successful
// public projection hide an unconfirmed save.
it('publishes the reviewed settings only after backup, retrying just the pinned change', async () => {
	let did = '';
	const saves: management.ManageWorldInput[] = [];
	const requests: string[] = [];
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
	vi.stubGlobal('localStorage', undefined);
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);

		if (request.method === 'GET') return Response.json({ did });
		requests.push(input);
		const body = await request.json();

		if (input.endsWith('.beginWorld'))
			return publicReservation(body.rotationKey, body.handle, Math.floor(Date.now() / 1000) + 3600);

		if (input.endsWith('.finishWorld')) {
			did = await didOfSignedGenesis(body.signedOperation);

			return Response.json({ did, handle: world.handle });
		}

		if (body.action === 'save') {
			saves.push(body);

			if (saves.length === 1) return Response.error();
		}

		return Response.json({
			world: did,
			public: true,
			membersOnly: false,
			revision: saves.length ? 'changed' : 'fresh',
			details: saves[0]?.details ?? { displayName: 'Ember', joinPolicy: 'invite' }
		});
	});
	const screen = await render(StartWorld, setup);
	const form = screen.getByRole('region', { name: 'World details' });
	await form.getByLabelText('World name').fill('Ember');
	await form.getByLabelText('In a few lines').fill('A public story.');
	await form.getByRole('button', { name: 'Review settings' }).click();
	expect(requests).toEqual([]);
	await form.getByRole('button', { name: 'Continue to World key' }).click();
	await screen.getByLabelText('Choose a backup passphrase').fill('local test only');
	await screen.getByRole('button', { name: 'Download World key' }).click();
	await screen.getByRole('checkbox').click();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Create World' }).click();
	const retry = screen.getByRole('button', { name: 'Retry settings' });
	const go = screen.getByRole('link', { name: 'Go to World' });
	await expect.element(retry).toBeVisible();
	await expect.element(go).not.toBeInTheDocument();
	await retry.click();
	await expect.element(go).toHaveAttribute('href', `/w/${encodeURIComponent(did)}`);
	expect(requests.filter((method) => method.endsWith('.finishWorld'))).toHaveLength(1);
	expect(saves).toHaveLength(2);
	expect(saves[1]).toEqual(saves[0]);
	expect(saves[0]).toMatchObject({
		actor,
		world: did,
		revision: 'fresh',
		op: expect.any(String),
		details: {
			description: 'A public story.',
			joinPolicy: 'invite'
		}
	});
});

// A delayed finish can outlive an edit elsewhere. Its public settings must never
// replace someone’s work or be sent to a different audience.
it('refuses to publish over another World, a private audience or a changed profile', async () => {
	const details = { displayName: 'Ember', joinPolicy: 'invite' };
	const fresh = { world: world.did, revision: 'first', details, public: true, membersOnly: false };

	for (const override of [
		{ world: actor },
		{ public: false },
		{ membersOnly: true },
		{ details: { ...details, config: {} } },
		{ details: { ...details, description: 'Changed' } }
	]) {
		const calls: string[] = [];
		vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
			const request = new Request(new URL(input, location.origin), init);
			calls.push((await request.json()).action);

			return Response.json({ ...fresh, ...override });
		});

		const screen = await render(SetupPublish, {
			world: world.did,
			actor,
			details: { ...details, joinPolicy: 'open' },
			onsettled: vi.fn()
		});

		await expect.element(screen.getByRole('alert')).toBeVisible();
		expect(calls).toEqual(['get']);
		await screen.unmount();
	}
});

// Consent redirects leave the current document. Cancelling must keep public
// prose editable, without starting either a reservation or a consent request.
it('keeps an edited public draft when the owner declines to leave for private consent', async () => {
	const network = vi.fn();
	vi.stubGlobal('fetch', network);
	vi.spyOn(window, 'confirm').mockReturnValue(false);
	const screen = await render(StartWorld, setup);
	await screen.getByLabelText('World name').fill('Ember');
	await screen.getByLabelText('In a few lines').fill('Keep this draft');
	await screen.getByRole('radio', { name: 'World members' }).click();
	await screen.getByRole('button', { name: 'Continue with World members' }).click();
	await screen.getByRole('radio', { name: 'Anyone' }).click();
	await expect.element(screen.getByLabelText('In a few lines')).toHaveValue('Keep this draft');
	expect(network).not.toHaveBeenCalled();
});

// A replay may return the saved revision after a second tab has replaced it.
it('does not confirm a stale settings receipt even if the public name is unchanged', async () => {
	const fresh = {
		world: world.did,
		public: true,
		membersOnly: false,
		revision: 'initial',
		details: { displayName: 'Ember', joinPolicy: 'invite' }
	};

	const details = { ...fresh.details, config: { genre: 'Mystery' } };
	const settled = vi.fn();
	vi.stubGlobal(
		'fetch',
		vi
			.fn()
			.mockResolvedValueOnce(Response.json(fresh))
			.mockResolvedValueOnce(Response.json({ ...fresh, revision: 'saved', details }))
			.mockResolvedValueOnce(
				Response.json({
					...fresh,
					revision: 'later',
					details: { ...details, config: { genre: 'Fantasy' } }
				})
			)
	);

	const screen = await render(SetupPublish, {
		world: world.did,
		actor,
		details,
		onsettled: settled
	});

	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(settled).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Continue without confirmation' }).click();
	expect(settled).toHaveBeenCalledWith(false);
});
