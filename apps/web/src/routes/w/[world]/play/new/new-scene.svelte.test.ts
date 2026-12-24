import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import type { at_motet_pilot_createpost as posts } from '@motet/lexicons';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { nextTid } from '#lib/tid.js';
import { changeDraft, readDraft } from '../[scene]/public-draft.js';
import NewScene from './+page.svelte';
import type { PageProps } from './$types';

const owner = { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'al.test' };
const guest = { did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb', handle: 'bea.test' };
const world = 'did:plc:cccccccccccccccccccccccc';
const scene = '3jzfcijpj2z2a';
const receipt = { scene, uri: `at://${world}/at.motet.pilot.scene/${scene}`, cid: 'bafy-scene' };
const destination = { world, scene, author: owner.did };
const prose = 'On the wharf a single lantern burned.';
const location = { id: '3jzfcijpj2z2b', name: 'The harbour' };
const retired = { id: '3jzfcijpj2z2c', name: 'Old town', archived: true };
const arc = { id: '3jzfcijpj2z2d', name: 'The shipwreck' };

function props(session = owner): PageProps {
	return {
		params: { world },
		form: null,
		data: {
			reader: DEFAULT_PREFERENCES,
			worldReaders: [],
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: true,
			session,
			world: { did: world, config: { locations: [location, retired], arcs: [arc] } },
			returnTo: `/w/${world}/play/new`,
			location: retired.id,
			arc: arc.id
		}
	};
}

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
});

async function draft() {
	const screen = await render(NewScene, props());
	await screen.getByRole('textbox', { name: 'Scene title' }).fill('Night watch');
	await screen.getByRole('textbox', { name: 'Opening post' }).fill(prose);

	return screen;
}

// A scene can commit after the player leaves. With no draft, Cancel used to
// discard the only operation that could recover it without opening a second one.
it('guards a delayed open and its exact retry even without opening prose', async () => {
	const pending = Promise.withResolvers<Response>();
	const sent: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', async (_input: RequestInfo | URL, init?: RequestInit) => {
		sent.push(String(init?.body));

		if (sent.length === 1) return pending.promise;

		return Response.json({ error: 'Forbidden' }, { status: 403 });
	});
	const screen = await render(NewScene, props());
	const open = screen.getByRole('button', { name: 'Open scene', exact: true });
	const unload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));
	await screen.getByRole('textbox', { name: 'Scene title' }).fill('Night watch');
	await open.click();
	await expect.element(screen.getByRole('link', { name: 'Cancel' })).not.toBeInTheDocument();
	expect(unload()).toBe(false);
	pending.resolve(new Response(null, { status: 504 }));
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	await expect.element(screen.getByText(/scene may already be open/)).toBeVisible();
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await open.click();
	await expect.element(open).toBeEnabled();
	expect(sent).toEqual([sent[0], sent[0]]);
	expect(unload()).toBe(false);
});

// A retry must not use a new op or leak prose in scene metadata. Picking a character
// includes their player only once even if they have other cards in the same World.
it('opens once with active places and the selected author, then waits for a separate public post', async () => {
	const sent: string[] = [];
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('listWorldCharacters')) {
			const characters = ['Fern', 'Poppy'].map((name, i) => ({
				author: guest.did,
				handle: guest.handle,
				card: {
					name,
					cid: 'bafy-card',
					rkey: `key${i}`,
					uri: `at://${guest.did}/at.motet.pilot.character/key${i}`
				}
			}));

			return Response.json({ characters });
		}

		if (url.includes('openScene')) {
			sent.push(String(init?.body));

			if (sent.length === 1) throw new Error('Lost scene receipt');

			if (sent.length === 2) return Response.json({ error: 'Forbidden' }, { status: 403 });

			return Response.json(receipt);
		}

		if (init?.method === 'POST') writes.push(url);

		return Response.json({ accounts: [owner] });
	});
	const screen = await draft();
	const place = screen.getByRole('combobox', { name: 'Location' });
	await expect.element(place).toHaveValue('');
	await expect.element(screen.getByRole('option', { name: retired.name })).not.toBeInTheDocument();
	await place.selectOptions(location.id);
	await screen.getByRole('button', { name: 'Find by character' }).click();
	await screen.getByRole('button', { name: /Fern/ }).click();
	await expect.element(screen.getByRole('button', { name: /Poppy/ })).not.toBeInTheDocument();
	const open = screen.getByRole('button', { name: 'Open scene', exact: true });
	await open.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Retry');
	await expect.element(place).toBeDisabled();
	await open.click();
	// A later refusal cannot establish whether the first request opened a scene.
	await expect.element(place).toBeDisabled();
	await open.click();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue(prose);
	expect(sent).toEqual([sent[0], sent[0], sent[0]]);
	expect(JSON.parse(sent[0])).toEqual({
		world,
		title: 'Night watch',
		op: expect.any(String),
		cast: [guest.did],
		location: location.id,
		arc: arc.id
	});
	expect(writes).toEqual([]);
	expect(JSON.stringify(localStorage)).not.toContain(prose);
});

async function openForPosting(
	create: (attempt: number, uri: string) => Response,
	check?: (uri: string) => Response
) {
	const rkey = nextTid();
	const character = `at://${owner.did}/at.motet.pilot.character/${rkey}`;
	const sent: posts.CreatePostInput[] = [];
	const opens: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('openScene')) {
			opens.push(String(init?.body));

			return Response.json(receipt);
		}

		if (url.includes('auth.getSession')) return Response.json(owner);

		if (url.includes('listCharacters'))
			return Response.json({
				characters: [{ name: 'Fern', uri: character, rkey, cid: 'bafy-card' }]
			});

		if (url.includes('createPost')) {
			const request: posts.CreatePostInput = JSON.parse(String(init?.body));
			sent.push(request);

			return create(sent.length, `at://${owner.did}/at.motet.pilot.post/${request.op}`);
		}

		if (check && url.includes('getPostStatus'))
			return check(new URL(url, window.location.href).searchParams.get('uri') ?? '');

		return Response.json({ accounts: [owner] });
	});
	const screen = await draft();
	await screen.getByRole('button', { name: 'Open scene' }).click();

	return { screen, sent, opens, character };
}

// Deleting a character before the first send must not strand the draft or
// silently publish it without a speaker. Only the player can change the byline.
it('lets the opener correct a missing speaker without losing edits or reopening the scene', async () => {
	const { screen, sent, opens, character } = await openForPosting((attempt, uri) => {
		if (attempt === 1) return Response.json({ error: 'NotFound' }, { status: 404 });

		return Response.json({ uri, cid: 'bafy-post', status: 'admitted' });
	});

	await screen.getByRole('button', { name: 'Choose character' }).click();
	const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
	await speaker.selectOptions(character);
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const edited = `${prose}\n\n  Then it went out.`;
	await editor.fill(edited);
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	await post.click();
	await expect.element(screen.getByText(/Post not sent/)).toBeVisible();
	await expect.element(editor).toHaveValue(edited);
	await expect.element(speaker).toHaveValue(character);
	await speaker.selectOptions('');
	expect(sent).toHaveLength(1);
	await post.click();
	await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
	expect(sent).toMatchObject([
		{ ...destination, body: edited, character },
		{ ...destination, body: edited }
	]);
	expect(sent[1].character).toBeUndefined();
	expect(sent[1].op).not.toBe(sent[0].op);
	expect(opens).toHaveLength(1);
});

// A lost createPost response cannot turn retry into a second post or scene. An
// admission for another CID must not clear the exact draft the player saved.
it('replays only the original post and keeps the draft until its exact version is admitted', async () => {
	let checks = 0;

	const { screen, sent, opens } = await openForPosting(
		(attempt, uri) => {
			if (attempt === 1) throw new Error('Lost response');

			if (attempt === 2) return Response.json({ error: 'NotFound' }, { status: 404 });

			return Response.json({ uri, cid: 'bafy-first', status: 'pending' });
		},
		(uri) => {
			checks++;

			return Response.json({
				uri,
				cid: checks === 1 ? 'bafy-other' : 'bafy-first',
				status: 'admitted'
			});
		}
	);

	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.element(screen.getByText('Draft saved in this browser.')).toBeVisible();
	const saved = readDraft(destination);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	const retry = screen.getByRole('button', { name: 'Retry same post' });
	await retry.click();
	// A subsequent 404 cannot unlock a possibly published version. Leave a copyable text view.
	await expect.element(retry).toBeEnabled();
	await expect.element(screen.getByText(prose)).toBeVisible();
	await expect
		.element(screen.getByRole('textbox', { name: 'Write a post' }))
		.not.toBeInTheDocument();
	await retry.click();
	const check = screen.getByRole('button', { name: 'Check admission' });
	await check.click();
	await expect.element(screen.getByText(/Could not confirm admission/)).toBeVisible();
	expect(readDraft(destination)).toEqual(saved);
	await check.click();
	await expect.element(screen.getByText(/Opening post admitted/)).toBeVisible();
	await expect.poll(() => readDraft(destination)).toBeNull();
	expect(sent).toEqual([sent[0], sent[0], sent[0]]);
	expect(sent[0]).toMatchObject({ ...destination, op: saved?.draft.op, body: prose });
	expect(opens).toHaveLength(1);
});

// A cookie switch between opening and posting must not seed the next writer’s
// composer or overwrite an existing local draft on return to the opener.
it('rechecks the opener before handing off prose and never replaces an existing draft', async () => {
	await changeDraft(
		destination,
		null,
		{ body: 'Earlier copy', register: 'in-character', op: nextTid() },
		new AbortController().signal
	);
	let active = guest;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('openScene') ? receipt : { accounts: [active] })
	);
	const screen = await draft();
	await screen.getByRole('button', { name: 'Open scene' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Check your account');
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await expect.element(editor).not.toBeInTheDocument();
	active = owner;
	await screen.getByRole('button', { name: 'Check account' }).click();
	await expect.element(editor).toHaveValue(prose);
	await screen.rerender(props(guest));
	await expect.element(screen.getByRole('textbox', { name: 'Opening post' })).toHaveValue('');
	await expect.element(editor).not.toBeInTheDocument();
	expect(readDraft(destination)?.draft.body).toBe('Earlier copy');
});
