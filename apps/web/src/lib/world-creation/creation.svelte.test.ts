import { encode } from '@ipld/dag-cbor';
import { base64url } from 'multiformats/bases/base64';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { didKey, exportBackup, generate } from '#lib/owner-key/index.js';
import '../../app.css';
import StartWorld from '#lib/screens/StartWorld.svelte';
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
	const screen = await render(WorldLink, { world });
	const check = screen.getByRole('button', { name: 'Check again' });
	const link = screen.getByRole('link', { name: /Go to World/ });

	await expect.element(check).toBeVisible();
	await screen.getByText('World ID').click();
	await expect.element(screen.getByText(world.did)).toBeVisible();
	linked = true;
	await check.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent(/different World/);
	await expect.element(link).not.toBeInTheDocument();
	projected = true;
	await check.click();
	await expect.element(link).toHaveAttribute('href', `/w/${encodeURIComponent(world.did)}`);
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
