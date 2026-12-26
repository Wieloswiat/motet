import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import AccountGuard from '#lib/components/AccountGuard.svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import CharacterForm from './CharacterForm.svelte';
import CardActions from './[rkey]/CardActions.svelte';
import { makePortrait } from './portrait.js';

const original = location.href;
const player = { did: 'did:plc:abcdefghijklmnopqrstuvwx', handle: 'player.test' };

const otherPlayer = { ...player, did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb' };

const personalKey = `motet.publishCharacter.v1:${player.did}`;
const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const worldKey = `${personalKey}:${world}`;
const scene = '3jzfcijpj2z2a';
const op = '3jzfcijpj2z3b';
const card = { name: 'Tern', author: player.did, op };

const receipt = {
	name: card.name,
	rkey: op,
	uri: `at://${player.did}/at.motet.pilot.character/${op}`,
	cid: 'public-version'
};

const application = { draft: { name: 'Private draft' }, version: '3lmw35fjjxx2j' };
const accepted = { member: player.did, status: 'accepted', version: application.version };
const confirmed = { world, member: true, applications: [accepted] };
const current = { ...confirmed, draft: application.draft };
const reserved = { ...confirmed, draft: { ...application.draft, publicationKey: op } };
const membership = { status: 'member', membersOnly: false };
const readStatus = { actor: player.did, world, action: 'status' };
const worldForm = { player, worldName: 'Harbour', context: { world }, standalone: true };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	history.replaceState(history.state, '', original);
	sessionStorage.removeItem(personalKey);
	sessionStorage.removeItem(worldKey);
	sessionStorage.removeItem(`${worldKey}:${application.version}`);
});

// Switching accounts replaces the document before an unpublished card has a saved copy.
it('keeps new character text when the player cancels an account change', async () => {
	vi.stubGlobal('confirm', () => false);
	const form = await render(CharacterForm, { player });
	const summary = form.getByRole('textbox', { name: 'Summary (optional)' });

	const switchAccount = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(switchAccount()).toBe(true);
	await summary.fill('Private notes');
	expect(switchAccount()).toBe(false);
	await expect.element(summary).toHaveValue('Private notes');
	await summary.fill('');
	expect(switchAccount()).toBe(true);
});

// The personal shelf has no parent permission check to unlock a stopped form.
it('keeps unsent prose off the network and restores it after the guard verifies the author', async () => {
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(url + (init.body ?? ''));

		return Response.json({ accounts: [player] });
	});
	const guard = await render(AccountGuard, { active: player.did });
	const form = await render(CharacterForm, { player });
	const summary = form.getByRole('textbox', { name: /Summary/ });
	const notes = 'An unpublished secret';
	await form.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await summary.fill(notes);
	await form.getByRole('button', { name: 'Preview sheet' }).click();
	await expect.element(form.getByText(notes)).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(form.getByText(notes)).not.toBeInTheDocument();
	await guard.getByRole('button', { name: 'Check again' }).click();
	await expect.element(summary).toHaveValue(notes);
	await summary.fill('Still editing');
	await expect.element(form.getByRole('button', { name: 'Publish character' })).toBeEnabled();
	await expect.element(form.getByRole('button', { name: 'Insert link in Summary' })).toBeEnabled();
	expect(requests).toEqual(['/oauth/accounts']);
	expect(sessionStorage.getItem(personalKey)).toBeNull();
});

// Editing an existing card keeps the fields mounted. Resume links, not a stale search or selection.
it('only lets the returning editor open a fresh picker without losing edits', async () => {
	vi.stubGlobal('fetch', async () => Response.json({ hits: [] }));

	const view = await render(CardActions, {
		player,
		card: { ...receipt, createdAt: '2026-03-01T12:15:00Z' }
	});

	await view.getByRole('button', { name: 'Edit card' }).click();
	const summary = view.getByRole('textbox', { name: /Summary/ });
	const insert = view.getByRole('button', { name: 'Insert link in Summary' });
	const search = view.getByRole('combobox');
	await summary.fill('Old friends');
	await insert.click();
	await search.fill('Private lookup');
	window.dispatchEvent(new Event('motet:stale-account'));
	notifyAccounts([otherPlayer, player]);
	await expect.element(insert).toBeDisabled();
	notifyAccounts([player]);
	await insert.click();
	await expect.element(search).toHaveValue('');
	await expect.element(summary).toHaveValue('Old friends');
});

function blockStorage() {
	return vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
		throw new DOMException('Full', 'QuotaExceededError');
	});
}

// A lost receipt may hide a successful publication. A fresh key on retry would duplicate it.
it('restores a pending public card only for its player and only retries on request', async () => {
	const attempts: string[] = [];
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		attempts.push(String(init.body));

		return Promise.reject(new TypeError('response lost'));
	});
	const form = await render(CharacterForm, { player });
	await userEvent.fill(form.getByRole('textbox', { name: 'Name' }), 'Tern');
	await userEvent.fill(form.getByRole('textbox', { name: 'Summary (optional)' }), 'Navigator');
	await userEvent.fill(form.getByRole('textbox', { name: 'Epithet' }), 'Wanderer');
	await form.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(form.getByRole('alert')).toBeVisible();
	await form.unmount();

	const other = await render(CharacterForm, {
		player: { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'other.test' }
	});

	await expect.element(other.getByRole('textbox', { name: 'Name' })).toHaveValue('');
	await other.unmount();

	const retry = await render(CharacterForm, { player });
	await expect.element(retry.getByRole('textbox', { name: 'Name' })).toHaveValue('Tern');
	await expect
		.element(retry.getByRole('textbox', { name: 'Summary (optional)' }))
		.toHaveValue('Navigator');
	await expect.element(retry.getByRole('textbox', { name: 'Epithet' })).toHaveValue('Wanderer');
	expect(attempts).toHaveLength(1);
	await retry.getByRole('button', { name: 'Retry publication' }).click();
	expect(attempts).toHaveLength(2);
	expect(attempts[1]).toEqual(attempts[0]);
});

// A moved account can refuse a text-only card. Cancelling renewal must not lose
// the reviewed text, start a second card or publish without another click.
it('offers renewal without a portrait and only retries the reviewed card', async () => {
	const denied = () => Response.json({ error: 'OAuthSessionRequired' }, { status: 403 });
	const requests = replies(denied(), Response.error(), denied());
	const first = await render(CharacterForm, { player });
	await first.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await first.getByRole('textbox', { name: 'Traits' }).fill('Navigator');
	await first.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(first.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(first.getByRole('alert')).not.toHaveTextContent(/portrait/i);
	await expect
		.element(first.getByRole('button', { name: 'Continue without portrait' }))
		.not.toBeInTheDocument();
	await first.unmount();

	history.replaceState(history.state, '', '?renewal=cancelled');
	const view = await render(CharacterForm, { player });
	await expect.element(view.getByText(/Permissions weren’t updated/)).toBeVisible();
	const traits = view.getByRole('textbox', { name: 'Traits' });
	await expect.element(traits).toHaveValue('Navigator');
	expect(requests).toHaveLength(1);
	const retry = view.getByRole('button', { name: 'Retry publication' });
	await retry.click();
	await expect.element(view.getByText(/Publication was not confirmed/)).toBeVisible();
	await retry.click();
	await expect.element(view.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(traits).toBeDisabled();
	expect(requests).toHaveLength(3);
	expect(requests[1]).toEqual(requests[0]);
	expect(requests[2]).toEqual(requests[0]);
});

async function portraitFile() {
	const canvas = new OffscreenCanvas(1200, 800);
	const brush = canvas.getContext('2d');

	if (!brush) throw new Error('Canvas unavailable');
	brush.fillStyle = '#19557f';
	brush.fillRect(300, 0, 600, 800);
	const image = await canvas.convertToBlob();

	return new File([image], 'photo.png', { type: 'image/png' });
}

// Selecting a portrait alone is an unsaved change. Preview must not upload the file or reveal its uncropped edges.
it('protects the portrait, previews locally and publishes only the reviewed crop and public fields', async () => {
	const sent: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		sent.push(String(init.body));

		return Promise.reject(new TypeError('response lost'));
	});

	const view = await render(CharacterForm, {
		props: { player, context: { world, scene: '3jzfcijpj2z2a' } }
	});

	await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
	await expect.element(view.getByRole('button', { name: 'Remove portrait' })).toBeEnabled();
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await view.getByRole('textbox', { name: 'Relationships' }).fill('Old friends');
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await view.getByRole('button', { name: 'Relationships' }).click();
	await expect.element(view.getByText('Old friends')).toBeVisible();
	await view.getByRole('button', { name: 'Back to fields' }).click();
	await expect
		.element(view.getByRole('textbox', { name: 'Relationships' }))
		.toHaveValue('Old friends');
	expect(sent).toHaveLength(0);
	await view.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	const body = JSON.parse(sent[0]);
	expect(body).toEqual({
		author: player.did,
		name: 'Tern',
		sheet: { relationships: 'Old friends' },
		op: expect.any(String),
		portraitJpeg: expect.stringMatching(/^\/9j\//)
	});
	const data = Uint8Array.from(atob(body.portraitJpeg), (c) => c.charCodeAt(0));
	const crop = await createImageBitmap(new Blob([data]));
	expect(crop.width * 4).toBe(crop.height * 3);
	expect(crop.height).toBeLessThanOrEqual(1024);
	crop.close();
});

// Older grants can publish text. Dropping the portrait must not also discard or publish the biography.
it.each(['immediately', 'after cancelling renewal'])(
	'lets an author remove a refused portrait and review the same text %s',
	async (when) => {
		const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
		let view = await render(CharacterForm, { player });
		await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
		await view.getByRole('textbox', { name: 'Appearance' }).fill('A navy coat');
		await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
		await view.getByRole('button', { name: 'Publish character' }).click();

		if (when === 'after cancelling renewal') {
			await expect.element(view.getByRole('button', { name: 'Update permissions' })).toBeVisible();
			await view.unmount();
			history.replaceState(history.state, '', '?renewal=cancelled');
			view = await render(CharacterForm, { player });
			await expect.element(view.getByText(/Permissions weren’t updated/)).toBeVisible();
		}

		await view.getByRole('button', { name: 'Continue without portrait' }).click();
		await expect
			.element(view.getByRole('textbox', { name: 'Appearance' }))
			.toHaveValue('A navy coat');
		expect(requests).toHaveLength(1);
		await view.getByRole('button', { name: 'Publish character' }).click();
		await expect
			.poll(() => requests[1])
			.toEqual({
				author: player.did,
				op: expect.any(String),
				name: 'Tern',
				sheet: { appearance: 'A navy coat' }
			});
	}
);

// A fresh denial after a lost reply must not free a new operation that could duplicate the first.
it.each(['first try', 'retry after refusal'])(
	'keeps the reviewed portrait and operation after a lost %s followed by a denial',
	async (when) => {
		const denied = () => Response.json({ error: 'OAuthSessionRequired' }, { status: 403 });

		const requests = replies(
			...(when === 'first try' ? [] : [denied()]),
			Response.error(),
			denied()
		);

		const first = await render(CharacterForm, {
			props: { player, standalone: true, context: { world, scene: '3jzfcijpj2z2a' } }
		});

		await first.getByRole('textbox', { name: 'Name' }).fill('Tern');
		await first.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
		await first.getByRole('button', { name: 'Publish character' }).click();

		if (when === 'retry after refusal') {
			await expect
				.element(first.getByRole('button', { name: 'Continue without portrait' }))
				.toBeVisible();
			await first.getByRole('button', { name: 'Retry publication' }).click();
		}

		await expect.element(first.getByText(/Publication was not confirmed/)).toBeVisible();
		await first.unmount();

		const retry = await render(CharacterForm, {
			props: { player, standalone: true, context: { world } }
		});

		await retry.getByRole('button', { name: 'Retry publication' }).click();
		await expect.element(retry.getByRole('button', { name: 'Update permissions' })).toBeVisible();
		await expect
			.element(retry.getByRole('button', { name: 'Continue without portrait' }))
			.not.toBeInTheDocument();
		await expect.element(retry.getByRole('button', { name: 'Remove portrait' })).toBeDisabled();
		expect(requests).toHaveLength(when === 'first try' ? 2 : 3);

		for (const request of requests) {
			expect(request).toEqual(requests[0]);
			expect(request).not.toHaveProperty('returnScene');
			expect(request).not.toHaveProperty('portraitRefused');
			expect(request).not.toHaveProperty('publicationRefused');
		}
	}
);

// A retry sent with the refusal still in storage could unlock a duplicate after a lost reply.
it('does not retry until it can retire the saved permission refusal', async () => {
	const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
	const view = await render(CharacterForm, { player });
	await view.getByRole('textbox', { name: 'Name' }).fill('Tern');
	await view.getByLabelText('Portrait', { exact: true }).upload(await portraitFile());
	await view.getByRole('button', { name: 'Publish character' }).click();
	await expect
		.element(view.getByRole('button', { name: 'Continue without portrait' }))
		.toBeVisible();
	blockStorage();
	await view.getByRole('button', { name: 'Retry publication' }).click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/browser storage/);
	expect(requests).toHaveLength(1);
});

// Older personal attempts kept a return scene. Treating that as listing consent
// could publish a new World association, or dropping it could create a second card.
it('recovers the original personal card and scene without requesting a World listing', async () => {
	const portraitJpeg = await makePortrait(await portraitFile());
	const input = { ...card, portraitJpeg, sheet: { traits: 'Scout' } };
	sessionStorage.setItem(
		personalKey,
		JSON.stringify({ ...input, returnWorld: world, returnScene: scene })
	);

	const requests = replies(
		Response.error(),
		Response.json({ ...receipt, hasPortrait: true, sheet: input.sheet })
	);

	const worldView = await render(CharacterForm, { props: worldForm });
	await expect.element(worldView.getByRole('textbox', { name: 'Traits' })).toHaveValue('Scout');
	expect(requests).toHaveLength(0);
	await worldView.getByRole('button', { name: 'Retry publication' }).click();
	await expect.poll(() => requests).toEqual([input]);
	await worldView.unmount();

	const shelf = await render(CharacterForm, { player });
	await shelf.getByRole('button', { name: 'Retry publication' }).click();
	const params = new URLSearchParams({ author: player.did, world, scene });
	await expect
		.element(shelf.getByRole('link', { name: 'Full card' }))
		.toHaveAttribute('href', `/characters/${op}?${params}`);
	expect(requests).toEqual([input, input]);
});

// A listing can be removed after a lost reply. A retry must not recreate the
// card or discard a private draft, and the player still needs a way to move on.
it.each(['conflict', 'missing card', 'invalid receipt'])(
	'can stop a listing retry after %s without changing another attempt',
	async (failure) => {
		const props = failure === 'conflict' ? worldForm : { ...worldForm, application };
		const key = failure === 'conflict' ? worldKey : `${worldKey}:${application.version}`;
		sessionStorage.setItem(personalKey, JSON.stringify({ ...card, name: 'Personal attempt' }));
		sessionStorage.setItem(key, JSON.stringify({ ...card, returnWorld: world }));
		const listing = { author: player.did, world, rkey: op };

		const requests = replies(
			Response.json(membership),
			...(failure === 'conflict' ? [] : [Response.json(reserved)]),
			Response.json(receipt),
			Response.error(),
			failure === 'invalid receipt'
				? Response.json({ ...listing, listingCid: true })
				: Response.json({ error: 'Unavailable' }, { status: failure === 'conflict' ? 409 : 404 })
		);

		const first = await render(CharacterForm, { props });
		await first.getByRole('button', { name: 'Retry publication' }).click();
		await expect.element(first.getByRole('button', { name: 'Retry World listing' })).toBeEnabled();
		await first.unmount();

		const retry = await render(CharacterForm, { props });
		const add = retry.getByRole('button', { name: 'Retry World listing' });
		await add.click();
		await expect.element(retry.getByRole('alert')).toBeVisible();
		const stop = retry.getByRole('button', { name: 'Stop retrying' });
		vi.stubGlobal('confirm', () => false);
		await stop.click();
		await expect.element(add).toBeEnabled();
		vi.stubGlobal('confirm', () => true);
		await stop.click();
		const name = retry.getByRole('textbox', { name: 'Name' });
		await expect.element(name).toBeEnabled();
		await retry.unmount();

		const fresh = await render(CharacterForm, { props });
		await expect
			.element(fresh.getByRole('textbox', { name: 'Name' }))
			.toHaveValue(failure === 'conflict' ? '' : application.draft.name);
		await fresh.unmount();
		const shelf = await render(CharacterForm, { player });
		await expect
			.element(shelf.getByRole('textbox', { name: 'Name' }))
			.toHaveValue('Personal attempt');
		const actor = player.did;
		const attempt = { ...listing, actor, action: 'add', op };
		const checks = failure === 'conflict' ? [readStatus] : [readStatus, readStatus];
		expect(requests).toEqual([...checks, card, attempt, attempt]);
	}
);

// Even a successful listing can leave the draft behind. Without a saved key,
// reopening it would offer a second publication. Renewal must not replace unsaved edits.
it.each(['publication', 'permission renewal'])(
	'keeps an edited application in place when storage fails before %s',
	async (step) => {
		const fields = [{ id: 'port', label: 'Home port', kind: 'short', required: true }];
		const draft = { name: card.name, fields, answers: [{ id: 'port', value: ['Private haven'] }] };
		const props = { ...worldForm, application: { ...application, draft } };

		const checks = () => [
			Response.json(membership),
			Response.json({ ...current, draft: { ...draft, publicationKey: op } })
		];

		const renewal = step === 'permission renewal';

		const requests = replies(
			...(renewal ? [Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })] : checks()),
			...checks(),
			Response.error(),
			...checks(),
			Response.error()
		);

		const blocked = blockStorage();
		vi.stubGlobal('confirm', () => false);
		const form = await render(CharacterForm, { props });
		const port = form.getByRole('textbox', { name: 'Home port' });
		await port.fill('Lighthouse');
		const publish = form.getByRole('button', { name: 'Publish character' });
		await publish.click();
		await expect.element(form.getByText(/browser storage/i)).toBeVisible();
		await expect.element(port).toHaveValue('Lighthouse');
		await expect.element(port).toBeEnabled();
		expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
			false
		);
		expect(requests).toEqual(renewal ? [readStatus] : [readStatus, readStatus]);
		blocked.mockRestore();
		await publish.click();
		await expect.element(form.getByRole('button', { name: 'Retry publication' })).toBeEnabled();
		const sent = requests.at(-1);
		expect(sent).toMatchObject({
			sheet: { fields, answers: [{ id: 'port', value: ['Lighthouse'] }] }
		});
		expect(JSON.stringify([sessionStorage, localStorage])).not.toContain('Private haven');
		await form.unmount();
		const retry = await render(CharacterForm, { props });
		await retry.getByRole('button', { name: 'Retry publication' }).click();
		await expect.element(retry.getByRole('button', { name: 'Retry publication' })).toBeEnabled();
		expect(requests.slice(-4)).toEqual([sent, readStatus, readStatus, sent]);
	}
);

// Do not discard the only draft before saving both receipts. Retrying in the same
// form must skip every confirmed step, even after losing the final discard reply.
it.each(['createCharacter', 'manageCharacter'])(
	'keeps the confirmed card when storage fills after %s',
	async (method) => {
		const props = { ...worldForm, application };
		sessionStorage.setItem(
			`${worldKey}:${application.version}`,
			JSON.stringify({ ...card, returnWorld: world })
		);
		const listing = { author: player.did, world, rkey: op };

		const requests = replies(
			Response.json(membership),
			Response.json(reserved),
			Response.json(receipt),
			Response.json({ ...listing, listingCid: 'listing' }),
			Response.error()
		);

		const respond = window.fetch;
		vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
			const response = await respond(url, init);

			if (url.endsWith(method)) blockStorage();

			return response;
		});
		vi.stubGlobal('confirm', () => false);
		const form = await render(CharacterForm, { props });
		await form.getByRole('button', { name: 'Retry publication' }).click();
		await expect.element(form.getByRole('alert')).toHaveTextContent(/browser storage/);
		expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
			false
		);
		const listed = method === 'manageCharacter';
		expect(requests).toHaveLength(listed ? 4 : 3);
		vi.restoreAllMocks();
		await form
			.getByRole('button', {
				name: listed ? 'Save receipt and discard draft' : 'Retry World listing'
			})
			.click();
		await expect.element(form.getByRole('alert')).toHaveTextContent(/draft/);
		await form.unmount();
		const restored = await render(CharacterForm, { props });
		await expect.element(restored.getByRole('link', { name: 'Full card' })).toBeVisible();
		await expect
			.element(restored.getByRole('button', { name: /publication|publish|listing/i }))
			.not.toBeInTheDocument();
		expect(requests).toEqual([
			readStatus,
			readStatus,
			card,
			{ ...listing, actor: player.did, action: 'add', op },
			{
				actor: player.did,
				world,
				action: 'discardDraft',
				version: application.version,
				op: `published-${op}`
			}
		]);
	}
);

// A late publication reply from a stale session must not list or discard on resume.
it.each(['World page', 'application'])(
	'resumes an interrupted %s publication only on request, under the same key',
	async (source) => {
		const reviewed = source === 'application';
		const key = reviewed ? `${worldKey}:${application.version}` : worldKey;
		sessionStorage.setItem(key, JSON.stringify({ ...card, returnWorld: world }));

		const checks = reviewed ? [membership, reserved] : [membership];
		const requests = replies(...[...checks, ...checks].map((check) => Response.json(check)));

		const respond = window.fetch;
		const late = Promise.withResolvers<Response>();
		const writes: string[] = [];
		vi.stubGlobal('fetch', (url: string, init: RequestInit) => {
			if (!url.endsWith('.createCharacter')) return respond(url, init);
			writes.push(String(init.body));

			return writes.length === 1 ? late.promise : Promise.resolve(Response.error());
		});

		const form = await render(CharacterForm, {
			props: { ...worldForm, application: reviewed ? application : undefined }
		});

		const retry = form.getByRole('button', { name: 'Retry publication' });
		const name = form.getByRole('textbox', { name: 'Name' });
		await retry.click();
		await expect.poll(() => writes.length).toBe(1);
		notifyAccounts([player]);
		window.dispatchEvent(new Event('motet:stale-account'));

		if (reviewed) await form.rerender({ suspended: true });
		notifyAccounts([]);
		await expect.element(name).not.toBeInTheDocument();
		notifyAccounts([otherPlayer, player]);
		await expect.element(name).not.toBeInTheDocument();
		notifyAccounts([player]);

		if (reviewed) {
			await expect.element(name).not.toBeInTheDocument();
			await form.rerender({ suspended: false });
		}

		await expect.element(retry).toBeEnabled();
		expect(writes).toHaveLength(1);
		late.resolve(Response.json(receipt));
		await retry.click();
		await expect.element(retry).toBeEnabled();
		expect(writes.map((body) => JSON.parse(body))).toEqual([card, card]);
		expect(requests).toEqual(
			reviewed ? [readStatus, readStatus, readStatus, readStatus] : [readStatus, readStatus]
		);
	}
);

const steps = ['reserveCharacter', 'createCharacter', 'manageCharacter', 'discardDraft'];

// Session storage belongs to one tab. A lost reply at any step must not let
// the next tab mint a second card, list a different address or discard on review.
it.each(steps)(
	'reuses the accepted draft’s public address in a fresh tab after losing %s',
	async (lost) => {
		const actor = player.did;
		const { version, draft } = application;
		const requests: object[] = [];
		let publicationKey = '';

		function published() {
			return Response.json({
				...draft,
				rkey: publicationKey,
				uri: `at://${actor}/at.motet.pilot.character/${publicationKey}`,
				cid: 'public-version'
			});
		}

		vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
			const input: { action?: string; op: string } = JSON.parse(String(init.body));
			requests.push(input);
			const step = url.endsWith('.applications') ? input.action : url.split('.').at(-1);

			if (step === 'reserveCharacter') publicationKey = input.op;

			if (step === lost) return Response.error();

			if (step === 'membership') return Response.json(membership);

			if (step === 'status') return Response.json(current);

			if (step === 'reserveCharacter') return Response.json(confirmed);

			if (step === 'createCharacter') return published();

			return Response.json({ world, author: actor, rkey: publicationKey, listingCid: 'listing' });
		});

		const first = await render(CharacterForm, { props: { ...worldForm, application } });
		expect(requests).toEqual([]);
		await first.getByRole('button', { name: 'Publish character' }).click();
		await expect.element(first.getByRole('alert')).toBeVisible();
		await first.unmount();
		sessionStorage.removeItem(`${worldKey}:${version}`);

		expect(publicationKey).toMatch(/^[234567ab][234567a-z]{12}$/);
		expect(publicationKey).not.toBe(version);
		const reserve = { actor, world, version, action: 'reserveCharacter', op: publicationKey };
		const create = { author: actor, ...draft, op: publicationKey };
		const listing = { author: actor, world, rkey: publicationKey };
		const add = { ...listing, actor, action: 'add', op: publicationKey };

		const discard = {
			actor,
			world,
			version,
			action: 'discardDraft',
			op: `published-${publicationKey}`
		};

		expect(requests).toEqual([
			readStatus,
			readStatus,
			...[reserve, create, add, discard].slice(0, steps.indexOf(lost) + 1)
		]);

		const saved = { ...draft, publicationKey };

		const retry = replies(
			Response.json(membership),
			Response.json({ ...current, draft: saved }),
			published(),
			Response.json({ ...listing, listingCid: 'listing' }),
			Response.error()
		);

		const next = await render(CharacterForm, {
			props: { ...worldForm, application: { draft: saved, version } }
		});

		await expect.element(next.getByRole('textbox', { name: 'Name' })).toHaveValue(draft.name);
		expect(retry).toEqual([]);
		await next.getByRole('button', { name: 'Publish character' }).click();
		await expect.element(next.getByRole('alert')).toHaveTextContent(/draft/);
		expect(retry).toEqual([readStatus, readStatus, create, add, discard]);
	}
);

// A racing tab can reserve first, or a stale response can describe an older
// acceptance. Neither confirms the reviewed card, even when the actor matches.
it.each(['conflict', 'old version'])(
	'keeps the reviewed text without publishing on a reservation %s',
	async (failure) => {
		const requests = replies(
			Response.json(membership),
			Response.json(current),
			failure === 'conflict'
				? Response.json({ error: 'Conflict' }, { status: 409 })
				: Response.json({ ...confirmed, applications: [{ ...accepted, version: 'old' }] })
		);

		const form = await render(CharacterForm, { props: { ...worldForm, application } });
		const name = form.getByRole('textbox', { name: 'Name' });
		await name.fill('Reviewed edit');
		await form.getByRole('button', { name: 'Publish character' }).click();
		await expect.element(form.getByRole('alert')).toBeVisible();
		await expect.element(name).toHaveValue('Reviewed edit');
		expect(requests).toEqual([
			readStatus,
			readStatus,
			{
				actor: player.did,
				world,
				action: 'reserveCharacter',
				version: application.version,
				op: expect.any(String)
			}
		]);
	}
);

// Rebinding a saved edit to another tab's address could publish the wrong version of the draft.
it('never sends a pending card when another key is reserved', async () => {
	sessionStorage.setItem(
		`${worldKey}:${application.version}`,
		JSON.stringify({ ...card, op: scene, returnWorld: world })
	);
	const requests = replies(Response.json(membership), Response.json(reserved));
	const form = await render(CharacterForm, { props: { ...worldForm, application } });
	await form.getByRole('button', { name: 'Retry publication' }).click();
	await expect.element(form.getByRole('alert')).toHaveTextContent(/changed/);
	await expect.element(form.getByRole('textbox', { name: 'Name' })).toHaveValue(card.name);
	expect(requests).toEqual([readStatus, readStatus]);
});

// An earlier tab may have edited the card before publishing. The original draft
// cannot stand in for consent to list the changed card or discard the draft.
it('opens the reserved card for review on a content conflict instead of listing it', async () => {
	const requests = replies(
		Response.json(membership),
		Response.json(reserved),
		Response.json({ error: 'CharacterConflict' }, { status: 409 })
	);

	const form = await render(CharacterForm, { props: { ...worldForm, application } });
	await form.getByRole('button', { name: 'Publish character' }).click();
	const params = new URLSearchParams({ author: player.did, world });
	await expect
		.element(form.getByRole('link', { name: 'Review existing card' }))
		.toHaveAttribute('href', `/characters/${op}?${params}`);
	await expect
		.element(form.getByRole('button', { name: /publication|publish|listing/i }))
		.not.toBeInTheDocument();
	expect(requests).toEqual([
		readStatus,
		readStatus,
		{ author: player.did, ...application.draft, op }
	]);
});

// A different tab can discard the draft or replace the application while the player remains a member.
it.each(['discarded', 'replaced'])(
	'keeps edits but never publishes a %s application draft',
	async (state) => {
		const status =
			state === 'discarded'
				? { ...current, draft: undefined }
				: { ...current, applications: [{ ...accepted, version: 'next' }] };

		const requests = replies(Response.json(membership), Response.json(status));
		const form = await render(CharacterForm, { props: { ...worldForm, application } });
		const name = form.getByRole('textbox', { name: 'Name' });
		await name.fill('Edited name');
		await form.getByRole('button', { name: 'Publish character' }).click();
		await expect.element(form.getByRole('alert')).toHaveTextContent(/draft/);
		await expect.element(name).toHaveValue('Edited name');
		expect(requests).toEqual([readStatus, readStatus]);
	}
);

// Consent returns to the pathname, where the World may no longer be public.
// Dropping the reviewed text or reusing the old page's audience would both be unsafe.
it('keeps edits through permission renewal but never publishes them into a changed audience', async () => {
	const requests = replies(
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		Response.json({ status: 'member', membersOnly: true })
	);

	const props = { ...worldForm, application };
	const first = await render(CharacterForm, { props });
	await first.getByRole('textbox', { name: 'Summary (optional)' }).fill('Edited at the table');
	await first.getByRole('button', { name: 'Publish character' }).click();
	await expect.element(first.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await first.unmount();

	const retry = await render(CharacterForm, { props });
	await expect
		.element(retry.getByRole('textbox', { name: 'Summary (optional)' }))
		.toHaveValue('Edited at the table');
	const status = { actor: player.did, world, action: 'status' };
	expect(requests).toEqual([status]);
	await retry.getByRole('button', { name: 'Retry publication' }).click();
	await expect.element(retry.getByRole('link', { name: 'Check membership' })).toBeVisible();
	expect(requests).toEqual([status, status]);
});

// Even a reply naming the intended record isn't proof of publication without a version.
it('never lists the card on a malformed publication receipt, even when the key matches', async () => {
	sessionStorage.setItem(worldKey, JSON.stringify({ ...card, returnWorld: world }));

	const requests = replies(
		Response.json({ status: 'owner', membersOnly: false }),
		Response.json({ ...receipt, cid: true })
	);

	const view = await render(CharacterForm, { props: worldForm });
	const retry = view.getByRole('button', { name: 'Retry publication' });
	await retry.click();
	await expect.poll(() => requests.length).toBeGreaterThan(1);
	await expect.element(retry).toBeEnabled();
	expect(requests).toEqual([{ actor: player.did, world, action: 'status' }, card]);
});

// Restoring a page from history can bring back an old form after a later attempt replaced it.
it('stopping an old listing leaves the newer character recoverable in the same World', async () => {
	const requests = replies();
	const older = { ...card, returnWorld: world, published: true };
	sessionStorage.setItem(worldKey, JSON.stringify(older));
	const stale = await render(CharacterForm, { props: worldForm });
	const newer = { ...older, op: '3jzfcijpj2z3c', name: 'Kite', published: false };
	sessionStorage.setItem(worldKey, JSON.stringify(newer));
	vi.stubGlobal('confirm', () => true);
	await stale.getByRole('button', { name: 'Stop retrying' }).click();
	await stale.unmount();
	const current = await render(CharacterForm, { props: worldForm });
	await expect.element(current.getByRole('textbox', { name: 'Name' })).toHaveValue('Kite');
	await expect.element(current.getByRole('button', { name: 'Retry publication' })).toBeVisible();
	expect(requests).toEqual([]);
});
