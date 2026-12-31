import { page as app } from '$app/state';
import type { at_motet_pilot_createpost } from '@motet/lexicons';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { replies } from '../../../../../../test/member-requests.js';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { afterEach, expect, it, vi } from 'vitest';
import AccountBar from '#lib/components/AccountBar.svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import AccountGuard from '#lib/components/AccountGuard.svelte';
import { nextTid } from '#lib/tid.js';
import { changeDraft, draftKey, readDraft, UnreadableDraft } from './public-draft.js';
import type { SceneControls } from '../scene-controls.js';
import ScenePage from './+page.svelte';
import PublicComposer from './PublicComposer.svelte';
import type { PageProps } from './$types';

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	window.localStorage.clear();
});

const localUpdate = { timeout: 1000 };
const world = { did: 'did:plc:world', displayName: 'A public World' };
const member = { did: 'did:plc:opener', handle: 'opener.example.test' };

const safety = {
	revision: 'v1',
	muted: [],
	blocked: [],
	words: [],
	content: 'warn',
	spoilers: 'warn'
};

function sceneRecord(state: string, cast: string[], turnDays?: number) {
	return {
		uri: 'at://did:plc:world/at.motet.pilot.scene/scene1',
		cid: 'bafy-scene',
		value: {
			$type: 'at.motet.pilot.scene',
			title: 'At the crossroads',
			state,
			cast,
			openedBy: member.did,
			...(turnDays !== undefined && { turnDays })
		}
	};
}

function props(state = 'open', cast = [member.did], turnDays?: number): PageProps {
	return {
		params: { world: world.did, scene: 'scene1' },
		form: null,
		data: {
			reader: DEFAULT_PREFERENCES,
			worldReaders: [],
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: true,
			session: member,
			world,
			sceneKey: 'scene1',
			returnTo: '/w/did:plc:world/play/scene1',
			scenePage: {
				world,
				posts: [],
				scene: sceneRecord(state, cast, turnDays)
			}
		}
	};
}

// Feed the account-bound GET through the real request and response decoder.
// Other calls use the scenario's own POST and refresh handlers.
function showScene(
	initial: PageProps,
	grants: SceneControls | null | ((actor: string | null) => Promise<Response>) = null
) {
	const handler = globalThis.fetch;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		if (!String(input).includes('.getSceneControls?')) return handler(input, init);

		if (!grants) return Response.json({ error: 'Forbidden' }, { status: 403 });

		if (grants instanceof Function)
			return grants(new Headers(init?.headers).get('X-Motet-Account'));

		return Response.json(grants);
	});

	return render(ScenePage, initial);
}

const ordered = () => props('open', [member.did], 7);

const turn = {
	world: world.did,
	scene: 'scene1',
	sceneCid: 'bafy-scene',
	days: 7,
	revision: 'first',
	current: member.did,
	dueAt: '2021-01-03T08:00:00Z',
	canPass: true,
	canAssign: false
};

// A signed-in session alone must not trigger member reads on free, closed or
// unsupported scenes. A stale public response must never grant turn controls.
it('checks turns only for a signed-in reader of the matching open ordered scene', async () => {
	const requests = replies(Response.json({ ...turn, sceneCid: 'old-cast' }));
	const anonymous = ordered();
	anonymous.data.session = null;
	const screen = await showScene(anonymous);
	await screen.rerender(props());
	await screen.rerender(props('closed', [member.did], 7));
	await screen.rerender(props('open', [member.did], 8));
	expect(requests).toEqual([]);
	await screen.rerender(ordered());
	await expect.element(screen.getByRole('button', { name: 'Reload scene' })).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Pass this turn' }))
		.not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toBeEnabled();
	expect(requests).toEqual([
		{ actor: member.did, world: world.did, scene: 'scene1', action: 'status' }
	]);
});

// Lost pass receipts and a queue that wraps to the same player must not grant
// a second pass against an old revision, even when the scene CID is unchanged.
it('retries one pinned pass, then uses the returned revision and refreshes conflicts without writing', async () => {
	const requests = replies(
		Response.json(turn),
		Response.error(),
		Response.json({ ...turn, revision: 'wrapped', dueAt: '2099-01-03T08:00:00Z' }),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({
			...turn,
			revision: 'paused',
			current: undefined,
			dueAt: undefined,
			canPass: false
		})
	);

	const screen = await showScene(ordered());
	const pass = screen.getByRole('button', { name: 'Pass this turn' });
	await expect.element(screen.getByText(/Overdue/)).toBeVisible();
	await pass.click();
	await screen.getByRole('button', { name: 'Retry turn change' }).click();
	await expect.element(screen.getByText(/^Due /)).toBeVisible();
	await pass.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('turn changed');
	await expect.element(pass).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh turn' }).click();
	await expect.element(screen.getByText('Turns paused')).toBeVisible();
	const check = { actor: member.did, world: world.did, scene: 'scene1', action: 'status' };
	const change = { ...check, action: 'pass', swapRecord: turn.sceneCid, op: expect.any(String) };
	expect(requests).toEqual([
		check,
		{ ...change, revision: 'first' },
		requests[1],
		{ ...change, revision: 'wrapped' },
		check
	]);
	expect(requests[3]).not.toEqual({ ...requests[1], revision: 'wrapped' });
});

// A selector based on the public cast would also offer unseated or Away players.
// A refresh can lose GM authority even when the public cast and scene CID stay the same.
it('assigns only a returned candidate, then drops controls even if the public cast is unchanged', async () => {
	const other = 'did:plc:another';
	const unavailable = 'did:plc:unavailable';
	const choices = { canAssign: true, eligible: [member.did, other] };
	const next = { ...turn, current: other, canPass: false, revision: 'new' };
	const sent: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/players') return Response.json([]);
		sent.push(String(init.body));

		if (sent.length === 1) return Response.json({ ...turn, ...choices });

		return Response.json(sent.length === 2 ? { ...next, ...choices } : next);
	});

	const screen = await showScene(props('open', [member.did, other, unavailable], 7), {
		setCast: true,
		close: false
	});

	const select = screen.getByRole('combobox', { name: 'Assign turn to' });
	await expect.element(select).toBeVisible();
	await expect.element(select.getByRole('option', { name: /unavailable/ })).not.toBeInTheDocument();
	await select.selectOptions(other);
	await screen.getByRole('button', { name: 'Assign turn' }).click();
	await expect.element(screen.getByText('Up next')).toBeVisible();
	await expect.element(select).toHaveValue('');
	await screen.getByRole('button', { name: 'Refresh turn' }).click();
	await expect.element(screen.getByText('Up next')).toBeVisible();
	await expect.element(select).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Pass this turn' }))
		.not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toBeEnabled();
	expect(JSON.parse(sent[1])).toEqual({
		actor: member.did,
		world: world.did,
		scene: 'scene1',
		action: 'assign',
		target: other,
		revision: 'first',
		swapRecord: turn.sceneCid,
		op: expect.any(String)
	});
});

// A scene opened before the archive can still name the same player and deadline.
// A late turn reply must stop both scene and cast writes without losing a saved draft.
it('keeps the saved draft readable when the member turn sees the archive before getWorld', async () => {
	await saveCopy(savedText);
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(url.includes('sceneTurn') ? { ...turn, archived: true, canPass: false } : member)
	);

	const screen = await showScene(props('open', [member.did], 7), { setCast: true, close: true });

	await screen.getByRole('button', { name: 'View saved draft' }).click();
	await expect.element(screen.getByText(savedText)).toBeVisible();
	await expect.element(screen.getByText('Archived', { exact: true })).toBeVisible();
	await expect.element(screen.getByRole('status').filter({ hasText: member.handle })).toBeVisible();

	for (const name of ['Pass this turn', 'Edit cast', 'Close scene', 'Post']) {
		await expect.element(screen.getByRole('button', { name, exact: true })).not.toBeInTheDocument();
	}

	expect(readDraft(destination)?.draft.body).toBe(savedText);
});

function notebook() {
	vi.spyOn(app, 'data', 'get').mockReturnValue({ session: member });

	return Response.json({
		actor: member.did,
		world: world.did,
		action: 'get',
		revision: crypto.randomUUID(),
		body: 'Check the inn.'
	});
}

// A fresh post check can discover a sign-out before the next account poll.
// Closing only the post picker would leave the private notebook visible.
it.each(['account switch', 'expired session', 'expired write'])(
	'clears visible notes and rejects late reads on %s without a browser notification',
	async (failure) => {
		const saved = notebook();
		const delayed = Promise.withResolvers<Response>();
		let reading: AbortSignal | undefined;
		const revoked = () => Response.json({ error: 'AuthRequired' }, { status: 401 });
		vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
			if (url.endsWith('.playerNotes')) {
				reading = init.signal ?? undefined;

				return failure === 'expired session' ? delayed.promise : saved;
			}

			if (url.endsWith('.getSession')) {
				if (failure === 'account switch') return Response.json({ did: 'did:web:river.test' });

				return failure === 'expired session' ? revoked() : Response.json(member);
			}

			return revoked();
		});
		const screen = await showScene(props());
		const notes = screen.getByRole('group', { name: 'Personal notes' });
		await screen.getByRole('button', { name: 'My notes' }).click();
		const field = screen.getByRole('textbox', { name: 'Notebook text' });

		if (failure !== 'expired session') await expect.element(field).toHaveValue('Check the inn.');
		await screen.getByRole('textbox', { name: 'Write a post' }).fill('We leave at dawn.');
		await screen.getByRole('button', { name: 'Post', exact: true }).click();
		await expect.element(notes).not.toBeInTheDocument();

		if (failure === 'expired session') expect(reading?.aborted).toBe(true);
		delayed.resolve(saved);
		notifyAccounts([member]);
		await expect.element(notes).not.toBeInTheDocument();
	}
);

// World archive outranks a stale scene version. A late archive must make
// unsaved notes read-only for copying, not destroy them with the post form.
it('accepts only a matching archive hint without exposing turns for a newer cast', async () => {
	const archived = { ...turn, archived: true, canPass: false, sceneCid: 'new-cast' };
	replies(
		Response.json({ ...archived, world: 'did:plc:elsewhere' }),
		Response.json({ ...archived, scene: 'scene2' }),
		notebook(),
		Response.json(archived),
		Response.json({ error: 'AuthRequired' }, { status: 401 })
	);

	const screen = await showScene(props('open', [member.did], 7), { setCast: true, close: true });

	const refresh = screen.getByRole('button', { name: 'Refresh turn' });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await refresh.click();
	await expect.element(refresh).toBeVisible();
	await editor.fill('My unfinished reply');
	await screen.getByRole('button', { name: 'My notes' }).click();
	await screen.getByRole('textbox', { name: 'Notebook text' }).fill('Keep the ledger safe.');
	await refresh.click();
	const notes = screen.getByRole('textbox', { name: 'Unsaved notes' });
	await expect.element(notes).toHaveValue('Keep the ledger safe.');
	await expect.element(notes).toHaveAttribute('readonly');
	await expect.element(screen.getByRole('button', { name: 'Save notes' })).not.toBeInTheDocument();
	await expect.element(screen.getByText('Archived', { exact: true })).toBeVisible();
	await expect.element(screen.getByText('My unfinished reply')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Reload scene' })).toBeVisible();
	await expect
		.element(screen.getByRole('status').filter({ hasText: member.handle }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: /Edit cast|Close scene|^Post$/ }))
		.not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:account-check-failed'));
	await expect.element(notes).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Resume notes' }).click();
	await expect
		.element(screen.getByRole('group', { name: 'Personal notes' }))
		.not.toBeInTheDocument();
	await expect.element(notes).not.toBeInTheDocument();
});

// A denied pass cannot keep the old deadline, offer another write or start consent.
it('clears member state on refusal and asks before renewing a missing grant', async () => {
	const requests = replies(
		Response.json(turn),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await showScene(ordered());
	const pass = screen.getByRole('button', { name: 'Pass this turn' });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	await pass.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText(/Overdue/)).not.toBeInTheDocument();
	await expect.element(pass).not.toBeInTheDocument();
	await expect.element(renew).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh turn' }).click();
	await expect.element(renew).toBeVisible();
	expect(requests).toHaveLength(3);
});

// A suspended document must lose member data even if the server still answers the request.
it.each(['motet:stale-account', 'motet:leaving-account', 'pagehide'])(
	'fences a late turn refresh on %s',
	async (event) => {
		replies(Response.json(turn));
		const screen = await showScene(ordered());
		const refresh = screen.getByRole('button', { name: 'Refresh turn' });
		await expect.element(refresh).toBeVisible();
		const pending = Promise.withResolvers<Response>();
		let signal: AbortSignal | undefined | null;
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			signal = init.signal;

			return pending.promise;
		});
		await refresh.click();
		window.dispatchEvent(new Event(event));
		expect(signal?.aborted).toBe(true);
		pending.resolve(Response.json(turn));
		await expect.element(refresh).not.toBeInTheDocument();
		await expect.element(screen.getByText(/Overdue/)).not.toBeInTheDocument();
	}
);

// Restoring the tab must not resurrect the last player's pass or discard their draft.
it('fetches a fresh turn only for the revalidated player and hides it on the next departure', async () => {
	const requests = replies(
		Response.json(turn),
		Response.json({
			...turn,
			current: undefined,
			dueAt: undefined,
			canPass: false,
			revision: 'paused'
		})
	);

	const screen = await showScene(ordered());
	const pass = screen.getByRole('button', { name: 'Pass this turn' });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await expect.element(pass).toBeVisible();
	await editor.fill('Keep this draft');
	window.dispatchEvent(new Event('pagehide'));
	notifyAccounts([{ ...member, did: 'did:plc:other' }, member]);
	await expect.element(pass).not.toBeInTheDocument();
	expect(requests).toHaveLength(1);
	notifyAccounts([member]);
	const paused = screen.getByText('Turns paused');
	await expect.element(paused).toBeVisible();
	await expect.element(pass).not.toBeInTheDocument();
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(paused).not.toBeInTheDocument();
	await expect.element(editor).toHaveValue('Keep this draft');
});

// On an empty scene the late arrival of another player's safety settings
// must not reveal their tools or cancel a choice made by the current player.
it('keeps prose editable but waits for this player’s safety check before showing scene tools', async () => {
	const first = 'did:web:alice.test';
	const second = 'did:web:river.test';
	const harbour = { ...world, did: 'did:web:harbour.test' };

	function visit(did: string) {
		const current = props();
		current.data.session = { did, handle: did.slice(8) };
		current.data.world = harbour;
		const scene = sceneRecord('open', [did]);
		scene.uri = `at://${harbour.did}/at.motet.pilot.scene/scene1`;
		scene.value.openedBy = did;
		current.data.scenePage = { world: harbour, posts: [], scene };

		return current;
	}

	const late = Promise.withResolvers<Response>();
	const current = Promise.withResolvers<Response>();
	const prompt = { prompt: nextTid(), target: second, roll: { count: 2, sides: 6, modifier: 3 } };
	const name = 'Lantern keeper';
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		const actor = new Headers(init.headers).get('X-Motet-Account');

		if (url.endsWith('.moderationSafety')) return actor === first ? late.promise : current.promise;

		if (!url.endsWith('.sceneTools')) return Response.error();

		return Response.json({
			actor,
			world: harbour.did,
			scene: 'scene1',
			sceneCid: 'bafy-scene',
			revision: nextTid(),
			canAsk: false,
			canAssign: false,
			prompts: [prompt],
			grants: [
				{
					controller: second,
					author: first,
					card: nextTid(),
					grant: nextTid(),
					name,
					cid: 'bafy-card'
				}
			]
		});
	});
	const screen = await showScene(visit(first));
	const tools = screen.getByRole('button', { name: 'NPCs and roll requests' });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('First draft');
	await expect.element(tools).not.toBeInTheDocument();
	await screen.rerender(visit(second));
	late.resolve(Response.json(safety));
	await editor.fill('On the wharf');
	await expect.element(tools).not.toBeInTheDocument();
	current.resolve(Response.json({ ...safety, blocked: [first] }));
	await tools.click();
	await screen.getByRole('button', { name: /Use roll/ }).click();
	expect(screen.container.textContent).not.toContain(name);
	await expect.element(editor).toHaveValue('On the wharf');
	await expect.element(screen.getByRole('button', { name: /Remove requested roll/ })).toBeVisible();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect
		.element(screen.getByRole('button', { name: /Remove requested roll/ }))
		.not.toBeInTheDocument();
	await expect.element(editor).toHaveValue('On the wharf');
});

// A slow host must not hold up the composer or give a later player the old controls.
it('keeps writing live while checking scene permissions and ignores a departed player’s grants', async () => {
	const pending = Promise.withResolvers<Response>();
	// The new reader asks for the original opener’s display name.
	replies(Response.json([]));

	const screen = await showScene(props(), async (actor) => {
		if (actor === member.did) return pending.promise;

		if (actor === 'did:plc:reader') return Response.json({ setCast: false, close: true });

		return Response.error();
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const edit = screen.getByRole('button', { name: 'Edit cast', exact: true });
	await editor.fill('The lantern is still lit.');
	await expect.element(edit).not.toBeInTheDocument();
	const second = props();
	second.data.session = { did: 'did:plc:reader', handle: 'reader.test' };
	await screen.rerender(second);
	const close = screen.getByRole('button', { name: 'Close scene', exact: true });
	await expect.element(close).toBeVisible();
	pending.resolve(Response.json({ setCast: true, close: false }));
	await pending.promise;
	await expect.element(close).toBeVisible();
	await expect.element(edit).not.toBeInTheDocument();
});

// Inferring authority from the opener/session, treating unavailable permissions
// as a grant, or sharing one grant between actions would leak write controls.
it.each([
	{ name: 'permission lookup unavailable', controls: null },
	{ name: 'neither grant', controls: { setCast: false, close: false } },
	{ name: 'cast-only grant', controls: { setCast: true, close: false } },
	{ name: 'close-only grant', controls: { setCast: false, close: true } },
	{ name: 'both grants', controls: { setCast: true, close: true } }
])(
	'shows only independently authorized scene actions for $name, never opener authority',
	async ({ controls }) => {
		const screen = await showScene(props(), controls);
		await expect
			.element(screen.getByRole('heading', { name: 'At the crossroads' }), localUpdate)
			.toBeVisible();
		const edit = screen.getByRole('button', { name: 'Edit cast', exact: true });
		const close = screen.getByRole('button', { name: 'Close scene', exact: true });

		if (controls?.close) await expect.element(close, localUpdate).toBeVisible();
		else await expect.element(close, localUpdate).not.toBeInTheDocument();

		if (controls?.setCast) {
			await expect.element(edit, localUpdate).toBeVisible();
			await edit.click();
			const input = screen.getByRole('combobox', { name: 'Add cast member' });
			await expect.element(input, localUpdate).toHaveValue('');
			await input.fill('did:plc:aaaaaaaaaaaaaaaaaaaaaaaa');
			await screen.getByRole('button', { name: 'Cancel cast edit' }).click();
			await expect.element(input, localUpdate).not.toBeInTheDocument();
			await expect.element(edit, localUpdate).toBeVisible();
		} else await expect.element(edit, localUpdate).not.toBeInTheDocument();
	}
);

// A GM can edit a cast but cannot read the roster. A stale public page
// must not offer private or archived members either, even if DIDs arrived.
it.each([{ status: 'member' }, { membersOnly: true }, { archived: true }])(
	'keeps manual cast edits available without disclosing members for %j',
	async (change) => {
		const did = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

		const requests = replies(
			Response.json({
				status: 'owner',
				membersOnly: false,
				members: [{ member: did, revision: 'active' }],
				...change
			})
		);

		const screen = await showScene(props(), { setCast: true, close: false });
		await screen.getByRole('button', { name: 'Edit cast' }).click();
		expect(requests).toHaveLength(0);
		await screen.getByRole('button', { name: 'Choose from members' }).click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(screen.getByText(did)).not.toBeInTheDocument();
		await expect.element(screen.getByRole('combobox', { name: 'Add cast member' })).toBeEnabled();
		expect(requests).toEqual([
			{ action: 'status', world: world.did, actor: member.did, membersOnly: false }
		]);
	}
);

// The World keeps the existing order on edits. Move buttons would promise a change it ignores.
it('allows changes to an ordered cast without promising to reorder it', async () => {
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(url.includes('sceneTurn') ? turn : [])
	);

	const screen = await showScene(props('open', [member.did, 'did:plc:another'], 7), {
		setCast: true,
		close: false
	});

	await screen.getByRole('button', { name: 'Edit cast' }).click();
	const remove = screen.getByRole('button', { name: /Remove .* from cast/ });
	await expect.element(remove).toBeEnabled();
	await expect
		.element(screen.getByRole('button', { name: /^Move .* (up|down)$/ }))
		.not.toBeInTheDocument();
	await remove.click();
	await expect.element(remove).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'Save cast' })).toBeEnabled();
});

const pier = { id: '3jzfcijpj2z2b', name: 'Old pier', archived: true };
const cave = { id: '3jzfcijpj2z2c', name: 'Blue cavern' };
const arc = { id: '3jzfcijpj2z2d', name: 'The shipwreck' };
const moving = { setCast: true, close: false, moveScene: true };

function placedScene() {
	const scene = sceneRecord('open', [member.did]);

	return {
		world: { ...world, config: { locations: [pier, cave], arcs: [arc] } },
		scene: { ...scene, value: { ...scene.value, location: pier.id, arc: arc.id } },
		posts: []
	};
}

// A retry after projection advances must not take a new swap, drop a missing
// character card or infer a clear from an arc whose catalogue hasn't loaded.
it('moves one axis with an exact retry while preserving unseen roles, notes and prose', async () => {
	const initial = props();
	const page = placedScene();
	page.world.config.arcs = [];
	const roles = [speakerCard('Ellis').uri];
	const scene = { ...page.scene, value: { ...page.scene.value, characters: roles } };
	initial.data.scenePage = { ...page, scene };
	const saved = notebook();
	const updated = { ...scene, cid: 'moved', value: { ...scene.value, location: cave.id } };
	const sent: string[] = [];
	const actors: (string | null)[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('.moderationSafety')) return Response.json(safety);

		if (url.endsWith('.playerNotes')) return saved;

		if (url.endsWith('.getSession')) return Response.json(member);

		if (url.includes('.getScene?'))
			return Response.json(sent.length ? { ...page, scene: updated } : initial.data.scenePage);

		if (!url.endsWith('.setSceneCast')) return Response.json([]);
		actors.push(new Headers(init.headers).get('X-Motet-Account'));
		sent.push(String(init.body));

		if (sent.length === 1) throw new Error('Lost reply');

		return Response.json({ scene: 'scene1', uri: updated.uri, cid: updated.cid });
	});
	const screen = await showScene(initial, { ...moving, characterCast: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('The lantern dims.');
	await screen.getByRole('button', { name: 'My notes' }).click();
	const notes = screen.getByRole('textbox', { name: 'Notebook text' });
	await expect.element(notes).toHaveValue('Check the inn.');
	await notes.fill('Keep this private.');
	await screen.getByRole('button', { name: 'Move scene' }).click();
	const location = screen.getByRole('combobox', { name: 'Location' });
	await expect.element(location).toHaveValue(pier.id);
	await expect
		.element(screen.getByRole('option', { name: 'Keep Old pier (archived)' }))
		.toBeInTheDocument();
	await expect.element(screen.getByRole('combobox', { name: 'Arc' })).not.toBeInTheDocument();
	await location.selectOptions(cave.id);
	await screen.getByRole('button', { name: 'Save scene changes' }).click();
	const retry = screen.getByRole('button', { name: 'Retry scene change' });
	await expect.element(retry).toBeVisible();
	await expect.element(location).toBeDisabled();
	expect(JSON.parse(sent[0])).toEqual({
		world: world.did,
		scene: 'scene1',
		swapRecord: scene.cid,
		op: expect.any(String),
		cast: [member.did],
		characters: roles,
		moveTo: { location: cave.id }
	});
	await retry.click();
	await expect.element(screen.getByText('Scene moved.')).toBeVisible();
	expect(sent).toEqual([sent[0], sent[0]]);
	expect(actors).toEqual([member.did, member.did]);
	await expect.element(screen.getByText(cave.name, { exact: true })).toBeVisible();
	await expect.element(editor).toHaveValue('The lantern dims.');
	await expect.element(notes).toHaveValue('Keep this private.');
});

// Returning to Keep must not trigger a recast or submit an archived ID.
// An older host must not receive the cast alone after refusing the move.
it('clears only an explicitly removed arc and never retries a refused move as a cast change', async () => {
	const initial = props();
	initial.data.scenePage = placedScene();
	const sent: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('.getScene?')) return Response.json(initial.data.scenePage);

		if (!url.endsWith('.setSceneCast')) return Response.json([]);
		sent.push(String(init.body));

		return Response.json({ error: 'SceneMoveUnavailable' }, { status: 409 });
	});
	const screen = await showScene(initial, moving);
	await screen.getByRole('button', { name: 'Edit cast' }).click();
	const location = screen.getByRole('combobox', { name: 'Location' });
	await location.selectOptions(cave.id);
	await location.selectOptions(pier.id);
	await screen.getByRole('button', { name: 'Save cast' }).click();
	await expect.element(screen.getByText('No changes to save.')).toBeVisible();
	await screen.getByRole('combobox', { name: 'Arc' }).selectOptions('');
	const added = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	await screen.getByRole('combobox', { name: 'Add cast member' }).fill(added);
	await screen.getByRole('button', { name: 'Save scene changes' }).click();
	await expect.element(screen.getByText(/Move not sent/)).toBeVisible();
	expect(sent.map((body) => JSON.parse(body))).toEqual([
		{
			world: world.did,
			scene: 'scene1',
			swapRecord: 'bafy-scene',
			op: expect.any(String),
			cast: [member.did, added],
			moveTo: { arc: '' }
		}
	]);
	await expect
		.element(screen.getByRole('button', { name: 'Retry scene change' }))
		.not.toBeInTheDocument();
});

// A World can change its settings, host or GM duties without changing a scene CID.
it.each(['lost duty', 'older host', 'retired location', 'new scene version', 'hidden tab'])(
	'refuses a move before sending when the dispatch check sees a %s',
	async (reason) => {
		const initial = props();
		initial.data.scenePage = placedScene();
		const fresh = placedScene();

		if (reason === 'retired location')
			fresh.world.config.locations = [pier, { ...cave, archived: true }];

		if (reason === 'new scene version') fresh.scene.cid = 'another';
		const sent: string[] = [];
		vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
			if (url.includes('.getScene?')) return Response.json(fresh);

			if (url.endsWith('.setSceneCast')) sent.push(String(init.body));

			return Response.error();
		});
		const check = Promise.withResolvers<Response>();
		let editing = false;

		const screen = await showScene(initial, async (actor) => {
			if (actor !== member.did) return Response.error();

			return editing ? check.promise : Response.json(moving);
		});

		await screen.getByRole('button', { name: 'Move scene' }).click();
		await screen.getByRole('combobox', { name: 'Location' }).selectOptions(cave.id);
		editing = true;
		await screen.getByRole('button', { name: 'Save scene changes' }).click();

		if (reason === 'hidden tab') window.dispatchEvent(new Event('pagehide'));
		check.resolve(
			Response.json({
				...moving,
				setCast: reason !== 'lost duty',
				moveScene: reason === 'older host' ? undefined : true
			})
		);
		await expect.element(screen.getByText(/Move not sent/)).toBeVisible();
		expect(sent).toEqual([]);
	}
);

// A post refresh can reveal a removal made in another tab. Saving the old
// cast against that newer CID would silently restore the removed player.
it('saves against the cast seen when editing began, even after posting', async () => {
	const removed = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	const added = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const sent: string[] = [];
	let uri = '';
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('auth.getSession')) return Response.json(member);

		if (url.includes('createPost')) {
			const post: at_motet_pilot_createpost.CreatePostInput = JSON.parse(String(init?.body));
			uri = `at://${member.did}/at.motet.pilot.post/${post.op}`;

			return Response.json({ uri, cid: 'bafy-post', status: 'admitted' });
		}

		if (url.includes('moderationSafety')) return Response.json(safety);

		if (url.includes('getScene')) {
			return Response.json({
				world,
				scene: { ...sceneRecord('open', [member.did]), cid: 'bafy-after-removal' },
				posts: [
					{
						uri,
						cid: 'bafy-post',
						author: member.did,
						place: { epoch: 0, seq: 0 },
						value: {
							$type: 'at.motet.pilot.post',
							register: 'in-character',
							body: 'The door closes.',
							createdAt: '2026-01-02T00:00:00Z'
						}
					}
				]
			});
		}

		if (url.includes('setSceneCast')) {
			sent.push(String(init?.body));

			return Response.json({ error: 'InvalidSwap' }, { status: 400 });
		}

		return Response.json([]);
	});

	const screen = await showScene(props('open', [member.did, removed]), {
		setCast: true,
		close: false
	});

	await screen.getByRole('button', { name: 'Edit cast' }).click();
	await screen.getByRole('combobox', { name: 'Add cast member' }).fill(added);
	await screen.getByRole('textbox', { name: 'Write a post' }).fill('The door closes.');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByText('Admitted. Your post is now in the scene.')).toBeVisible();
	await screen.getByRole('button', { name: 'Save cast' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(sent.map((body) => JSON.parse(body))).toMatchObject([
		{ swapRecord: 'bafy-scene', cast: [member.did, removed, added] }
	]);
	await expect
		.element(screen.getByRole('button', { name: 'Retry scene change' }))
		.not.toBeInTheDocument();
	await screen.getByText('Player · bbbbbbbb', { exact: true }).click();
	await expect.element(screen.getByText(added, { exact: true })).toBeVisible();
	await screen.getByRole('button', { name: 'Cancel cast edit' }).click();
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
});

// The saved CID belongs to the scene, but the posts and archive hint in a late
// projection belong to the old visit. Neither may replace a resumed reading position.
it('checks a saved cast at the new place without rewinding later posts or losing the draft', async () => {
	const held = Promise.withResolvers<Response>();
	const cast = [member.did, 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa'];
	const updated = { ...sceneRecord('open', [member.did]), cid: 'bafy-updated' };
	const reads: (string | null)[] = [];
	let writes = 0;

	function post(seq: number) {
		return {
			admission: { uri: `at://${world.did}/at.motet.pilot.admission/${seq}`, cid: `a${seq}` },
			uri: `at://${member.did}/at.motet.pilot.post/${seq}`,
			cid: `p${seq}`,
			author: member.did,
			place: { epoch: 1, seq },
			value: {
				$type: 'at.motet.pilot.post',
				register: 'in-character',
				body: `Lantern ${seq}`,
				createdAt: '2026-01-02T00:00:00Z'
			}
		};
	}

	vi.stubGlobal('fetch', async (input: string) => {
		if (input.includes('moderationSafety')) return Response.json(safety);

		if (input.includes('setSceneCast')) {
			writes++;

			return Response.json({ scene: 'scene1', uri: updated.uri, cid: updated.cid });
		}

		if (input.includes('.getScene?')) {
			const cursor = new URL(input, location.origin).searchParams.get('cursor');
			reads.push(cursor);

			if (!cursor) return held.promise;

			if (cursor === '1:10') return Response.json({ world, scene: updated, posts: [post(11)] });

			return Response.json({ world, scene: updated, posts: [post(10)], cursor: '1:10' });
		}

		return Response.json([]);
	});
	const screen = await showScene(props('open', cast), { setCast: true, close: false });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('A lamp is still lit.');
	await screen.getByRole('button', { name: 'Edit cast' }).click();
	await screen.getByRole('button', { name: /Remove .* from cast/ }).click();
	await screen.getByRole('button', { name: 'Save cast' }).click();
	await expect.poll(() => reads).toEqual([null]);

	const resumed = props('open', cast);
	resumed.data.from = { epoch: 1, seq: 10 };
	resumed.data.scenePage = {
		world,
		scene: sceneRecord('open', cast),
		posts: [post(10)],
		cursor: '1:10'
	};
	await screen.rerender(resumed);
	const more = screen.getByRole('button', { name: 'Load more posts' });
	await more.click();
	await expect.element(screen.getByText('Lantern 11')).toBeVisible();
	held.resolve(
		Response.json({
			world: { ...world, config: { archived: true } },
			scene: updated,
			posts: [post(0)],
			cursor: '1:0'
		})
	);
	await expect.element(screen.getByText('Cast updated.')).toBeVisible();
	expect(writes).toBe(1);
	expect(reads).toContain('1:9');
	await expect.element(screen.getByText('Lantern 10')).toBeVisible();
	await expect.element(screen.getByText('Lantern 11')).toBeVisible();
	await expect.element(more).not.toBeInTheDocument();
	await expect.element(editor).toHaveValue('A lamp is still lit.');
	vi.stubGlobal('confirm', () => false);
	const leaving = new Event('motet:before-sign-out', { cancelable: true });
	window.dispatchEvent(leaving);
	expect(leaving.defaultPrevented).toBe(true);
});

// A place link can change the loaded page without changing the player or scene. A
// refusal after a lost reply doesn't establish whether the first write committed.
it('keeps an uncertain cast change pinned across reading positions, but not account changes', async () => {
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (input: string, init?: RequestInit) => {
		if (!input.includes('setSceneCast')) return Response.json([]);
		requests.push(String(init?.body));

		if (requests.length === 1) throw new Error('lost response');

		return Response.json({ error: 'InvalidSwap' }, { status: 400 });
	});
	const screen = await showScene(props(), { setCast: true, close: false });
	await screen.getByRole('button', { name: 'Edit cast' }).click();
	await screen
		.getByRole('combobox', { name: 'Add cast member' })
		.fill('did:plc:aaaaaaaaaaaaaaaaaaaaaaaa');
	await screen.getByRole('button', { name: 'Save cast' }).click();
	const retry = screen.getByRole('button', { name: 'Retry scene change' });
	await expect.element(retry).toBeVisible();
	const later = props();
	later.data.from = { epoch: 1, seq: 10 };
	await screen.rerender(later);
	await retry.click();
	await expect.element(retry).toBeEnabled();
	expect(requests).toHaveLength(2);
	expect(requests[1]).toBe(requests[0]);
	const other = props();
	other.data.session = { did: 'did:plc:another', handle: 'other.example.test' };
	await screen.rerender(other);
	await expect.element(retry).not.toBeInTheDocument();
});

// An accidental session/opener fallback could expose mutations or the
// authenticated composer while an anonymous reader views the public scene.
it('anonymous readers can read a scene without seeing mutation or posting inputs', async () => {
	const anonymous = props();
	anonymous.data.session = null;
	const screen = await showScene(anonymous);
	await expect
		.element(screen.getByRole('heading', { name: 'At the crossroads' }), localUpdate)
		.toBeVisible();
	await expect
		.element(screen.getByText('Sign in to write a post.', { exact: true }), localUpdate)
		.toBeVisible();

	for (const name of ['Post', 'Edit cast', 'Close scene']) {
		await expect
			.element(screen.getByRole('button', { name, exact: true }), localUpdate)
			.not.toBeInTheDocument();
	}

	await expect
		.element(screen.getByRole('textbox', { name: 'Write a post' }), localUpdate)
		.not.toBeInTheDocument();
});

// Checking only sign-in or grants, rather than scene state, would expose a
// composer and scene mutations after closure despite the tenor refusing them.
it('closed scenes explain posting refusal and hide all scene writes even for the authorized opener', async () => {
	const screen = await showScene(props('closed'), { setCast: true, close: true });
	await expect
		.element(
			screen
				.getByRole('status')
				.filter({ hasText: 'This scene is closed. New posts are not accepted.' }),
			localUpdate
		)
		.toBeVisible();
	await expect
		.element(screen.getByRole('textbox', { name: 'Write a post' }), localUpdate)
		.not.toBeInTheDocument();

	for (const name of ['Post', 'Edit cast', 'Close scene', 'Save cast']) {
		await expect
			.element(screen.getByRole('button', { name, exact: true }), localUpdate)
			.not.toBeInTheDocument();
	}
});

// Closing a scene stops posts irreversibly. Requiring explicit confirmation prevents
// accidental closure from a misclick beside Edit cast while still letting Confirm close proceed.
it('requires confirmation before closing a scene and sends no request when cancelled', async () => {
	const calls: string[] = [];
	vi.stubGlobal('fetch', (input: RequestInfo | URL) => {
		calls.push(String(input));

		return Promise.resolve(new Response('{}', { status: 500 }));
	});

	const screen = await showScene(props(), { setCast: true, close: true });
	await screen.getByRole('button', { name: 'Close scene', exact: true }).click();
	await expect
		.element(screen.getByRole('dialog', { name: 'Close this scene?' }), localUpdate)
		.toBeVisible();
	await screen.getByRole('button', { name: 'Cancel', exact: true }).click();
	await expect
		.element(screen.getByRole('dialog', { name: 'Close this scene?' }), localUpdate)
		.not.toBeInTheDocument();
	expect(calls).toEqual([]);
});

// Clearing the composer while admission is still pending would destroy the writer's prose
// if the outbox later refuses the post; drafts must also survive a page reload.
it('only saves on request and keeps resumed prose when pending admission is refused', async () => {
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json(member)));
	const draftText = 'Lady Maren folded the letter twice before answering.';
	const first = await showScene(props(), { setCast: false, close: false });
	const box = first.getByRole('textbox', { name: 'Write a post' });
	await userEvent.fill(box, draftText);
	expect(JSON.stringify(localStorage)).not.toContain(draftText);
	await first.getByRole('button', { name: 'Save draft' }).click();
	await expect.element(first.getByText('Draft saved in this browser.')).toBeVisible();
	first.unmount();

	let uri = '';

	vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('auth.getSession')) return Promise.resolve(Response.json(member));

		if (url.includes('at.motet.pilot.createPost')) {
			const post: at_motet_pilot_createpost.CreatePostInput = JSON.parse(String(init?.body));
			uri = `at://${member.did}/at.motet.pilot.post/${post.op}`;

			return Promise.resolve(Response.json({ uri, cid: 'bafy-post', status: 'pending' }));
		}

		if (url.includes('at.motet.pilot.getPostStatus')) {
			return Promise.resolve(
				Response.json({ uri, cid: 'bafy-post', status: 'refused', reason: 'Forbidden' })
			);
		}

		return Promise.resolve(new Response('{}', { status: 404 }));
	});

	const second = await showScene(props(), { setCast: false, close: false });
	const restored = second.getByRole('textbox', { name: 'Write a post' });
	await expect.element(restored, localUpdate).toHaveValue('');
	await second.getByRole('button', { name: 'Resume draft' }).click();
	await expect.element(restored, localUpdate).toHaveValue(draftText);
	await second.getByRole('button', { name: 'Post', exact: true }).click();
	await expect
		.element(second.getByRole('status').filter({ hasText: 'Refused: Forbidden' }), localUpdate)
		.toBeVisible();
	await expect.element(restored, localUpdate).toHaveValue(draftText);
});

const destination = { author: member.did, world: world.did, scene: 'scene1' };
const savedText = 'Beside the windmill.';

async function saveCopy(body: string): Promise<void> {
	await changeDraft(
		destination,
		readDraft(destination),
		{
			op: nextTid(),
			body,
			register: 'in-character'
		},
		new AbortController().signal
	);
}

// A world-only key would expose the draft to another writer; even a correct
// key cannot detect sign-out in another tab without checking the active account.
it('only resumes a draft for its author in the same World and scene', async () => {
	await saveCopy(savedText);
	const other = { ...member, did: 'did:plc:another' };
	const different = props('open', [member.did, other.did]);
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('auth.getSession') ? other : [])
	);
	different.data.session = other;
	const another = await showScene(different);
	await expect.element(another.getByRole('textbox', { name: 'Write a post' })).toBeVisible();
	await expect
		.element(another.getByRole('button', { name: 'Resume draft' }))
		.not.toBeInTheDocument();
	await another.unmount();
	expect(readDraft({ ...destination, author: other.did })).toBeNull();
	expect(readDraft({ ...destination, world: 'did:plc:other' })).toBeNull();
	expect(readDraft({ ...destination, scene: 'scene2' })).toBeNull();
	const stale = await showScene(props());
	await stale.getByRole('button', { name: 'Resume draft' }).click();
	await expect.element(stale.getByText(/Your account changed/)).toBeVisible();
	await expect.element(stale.getByRole('textbox', { name: 'Write a post' })).toHaveValue('');
	expect(readDraft(destination)?.draft.body).toBe(savedText);
});

// An unconditional delete after admission would erase a second tab's newer draft.
it('admission clears only the submitted version, not a later saved copy', async () => {
	await saveCopy(savedText);
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		if (String(input).includes('auth.getSession')) return Response.json(member);

		if (String(input).includes('createPost')) {
			const request: at_motet_pilot_createpost.CreatePostInput = JSON.parse(String(init?.body));
			await saveCopy('Another chapter.');

			return Response.json({
				uri: `at://${member.did}/at.motet.pilot.post/${request.op}`,
				cid: 'first',
				status: 'admitted'
			});
		}

		return Response.json(props().data.scenePage);
	});

	const screen = await showScene(props());
	await screen.getByRole('button', { name: 'Resume draft' }).click();
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByText(/Your post was admitted/)).toBeVisible();
	await expect.element(screen.getByRole('textbox', { name: 'Write a post' })).toHaveValue('');
	expect(readDraft(destination)?.draft.body).toBe('Another chapter.');
});

function speakerCard(name: string) {
	const rkey = nextTid();

	return { name, rkey, uri: `at://${member.did}/at.motet.pilot.character/${rkey}`, cid: 'card' };
}

function castPage(
	roles: { uri: string; name: string }[],
	cards = roles,
	requestedCharacter?: string
) {
	const initial = props();
	const scene = sceneRecord('open', [member.did]);
	initial.data.requestedCharacter = requestedCharacter;
	initial.data.scenePage = {
		world,
		posts: [],
		characters: cards,
		scene: { ...scene, value: { ...scene.value, characters: roles.map(({ uri }) => uri) } }
	};

	return initial;
}

// A live role change can arrive while a draft is open. Resolving names alone
// must not free a player to narrate, or overwrite their saved speaker.
it('requires a new IC speaker after reassignment but keeps OOC by player and the draft intact', async () => {
	const old = speakerCard('Maren');
	const current = speakerCard('Julian');
	const draft = { op: nextTid(), body: savedText, register: 'in-character', character: old.uri };
	await changeDraft(destination, null, draft, new AbortController().signal);
	const sent: at_motet_pilot_createpost.CreatePostInput[] = [];
	let active = member.did;
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('auth.getSession')) return Response.json({ ...member, did: active });
		sent.push(JSON.parse(String(init.body)));

		return Response.json({ error: 'InvalidCharacter' }, { status: 400 });
	});

	const screen = await showScene(castPage([old, current], [current]));
	const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await expect.element(speaker).toHaveValue(current.uri);
	await expect
		.element(screen.getByRole('option', { name: 'No character' }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Resume draft' }).click();
	await expect.element(editor).toHaveValue(savedText);
	await expect.element(speaker).toHaveValue(old.uri);
	await expect.element(post).toBeDisabled();
	await speaker.selectOptions(current.uri);
	active = 'did:plc:other';
	await post.click();
	await expect.element(screen.getByText(/Your account changed/)).toBeVisible();
	expect(sent).toEqual([]);
	await expect.element(post).toBeDisabled();
	active = member.did;
	notifyAccounts([member]);
	await post.click();
	await expect.element(screen.getByText(/The cast changed/)).toBeVisible();
	await screen.rerender(castPage([old, current], []));
	await expect.element(editor).toHaveValue(savedText);
	await expect.element(speaker).toHaveValue(current.uri);
	await expect.element(post).toBeDisabled();
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await post.click();
	await expect.poll(() => sent.length).toBe(2);
	expect(sent[0]).toMatchObject({ ...destination, character: current.uri, body: savedText });
	expect(sent[1]).toMatchObject({ ...destination, register: 'out-of-character', body: savedText });
	expect(sent[1].character).toBeUndefined();
	expect(sent[1].op).not.toBe(sent[0].op);
	expect(readDraft(destination)?.draft).toMatchObject(draft);
});

// A Write as link can select the second role. If it disappears mid-post,
// substituting the first role would rewrite the draft and lose its retry key.
it('saves the original speaker after a cast change and retries exactly if restored', async () => {
	const first = speakerCard('Dara');
	const linked = speakerCard('Maren');
	const sent: at_motet_pilot_createpost.CreatePostInput[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('auth.getSession')) return Response.json(member);
		sent.push(JSON.parse(String(init.body)));
		throw new Error('Lost response');
	});

	const screen = await showScene(castPage([first, linked], undefined, linked.uri));
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
	await expect.element(speaker).toHaveValue(linked.uri);
	await screen.getByRole('textbox', { name: 'Write a post' }).fill(savedText);
	await post.click();
	await expect.element(screen.getByText(/Lost response/)).toBeVisible();
	expect(sent[0]).toMatchObject({ character: linked.uri, body: savedText });
	await screen.rerender(castPage([first], undefined, linked.uri));
	await expect.element(post).toBeDisabled();
	await expect.element(speaker).toHaveValue(linked.uri);
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect
		.poll(() => readDraft(destination)?.draft)
		.toMatchObject({
			character: linked.uri,
			body: savedText,
			op: sent[0].op
		});
	await screen.rerender(castPage([first, linked], undefined, linked.uri));
	await post.click();
	await expect.poll(() => sent).toEqual([sent[0], sent[0]]);
});

// An empty scene has no posts to trigger filtering. A cast link, avatar title or
// turn option can still reveal a name before the check or after a new block.
it('filters the cast and turn together without undoing an edit or clearing hidden roles', async () => {
	const other = 'did:plc:another';
	const mine = speakerCard('Maren');
	const guest = speakerCard('Dara');
	guest.uri = guest.uri.replace(member.did, other);
	const cast = [member.did, other];
	const initial = props();
	const scene = sceneRecord('open', cast, 7);
	initial.data.scenePage = {
		world,
		posts: [],
		characters: [mine, guest],
		scene: { ...scene, value: { ...scene.value, characters: [mine.uri, guest.uri] } }
	};
	const pending = Promise.withResolvers<Response>();
	let checks = 0;
	const sent: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('moderationSafety')) {
			checks++;

			return checks === 1 ? pending.promise : Response.json({ ...safety, blocked: [other] });
		}

		if (url.includes('sceneTurn'))
			return Response.json({
				...turn,
				current: other,
				canPass: false,
				canAssign: true,
				eligible: cast
			});

		if (url.includes('setSceneCast')) sent.push(String(init.body));

		return Response.error();
	});
	const screen = await showScene(initial, { setCast: true, close: false, characterCast: true });
	await screen.getByRole('button', { name: 'Edit cast' }).click();
	await expect.element(screen.getByRole('combobox', { name: 'Assign turn to' })).toBeVisible();

	const hidden = () => {
		expect(document.body.textContent).not.toContain('Dara');
		expect(document.querySelector('[title*="Dara"], [aria-label*="Dara"]')).toBeNull();
	};

	hidden();
	pending.resolve(Response.json(safety));
	await expect.element(screen.getByRole('link', { name: 'Dara', exact: true })).toBeVisible();
	await screen.getByRole('button', { name: /Remove Maren/ }).click();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.poll(() => checks).toBe(2);
	await expect.element(screen.getByText('Checking safety settings…')).not.toBeInTheDocument();
	hidden();
	await screen.getByRole('button', { name: 'Save cast' }).click();
	await expect.poll(() => sent.length).toBe(1);
	expect(JSON.parse(sent[0])).toMatchObject({ cast, characters: [guest.uri] });
});

// A projection may lack deleted cards. Keeping only named characters would
// accidentally give the remaining player unrestricted in-character posting.
it('removes all roles of a removed player without dropping another player’s unavailable card', async () => {
	const other = 'did:plc:another';
	const mine = speakerCard('Maren');
	const guest = speakerCard('Dara');
	guest.uri = guest.uri.replace(member.did, other);
	const initial = props();
	const scene = sceneRecord('open', [member.did, other]);
	initial.data.scenePage = {
		world,
		posts: [],
		characters: [guest],
		scene: { ...scene, value: { ...scene.value, characters: [mine.uri, guest.uri] } }
	};
	const sent: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/players') return Response.json([]);

		if (url.includes('moderationSafety')) return Response.json(safety);
		sent.push(String(init.body));

		return Response.error();
	});
	const screen = await showScene(initial, { setCast: true, close: false, characterCast: true });
	await expect
		.element(screen.getByRole('link', { name: 'Dara' }))
		.toHaveAttribute('href', `/characters/public/did%3Aplc%3Aanother/${guest.rkey}`);
	await screen.getByRole('button', { name: 'Edit cast' }).click();
	await screen.getByRole('button', { name: /Remove .* from cast/ }).click();
	await screen.getByRole('button', { name: 'Save cast' }).click();
	await expect.poll(() => sent.length).toBe(1);
	expect(JSON.parse(sent[0])).toMatchObject({ cast: [member.did], characters: [mine.uri] });
});

// A fresh card may not yet appear in the World directory. The link can select
// it but must not publish the post before the writer reviews and sends it.
it('returns to an empty editor as the exact new character and posts only on request', async () => {
	const card = speakerCard('Maren');
	const sent: at_motet_pilot_createpost.CreatePostInput[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).endsWith(`getCharacter?rkey=${card.rkey}`) ? card : member)
	);

	const screen = await render(PublicComposer, {
		...destination,
		requestedCharacter: card.uri,
		blocked: false,
		closed: false,
		onpost: async (post: at_motet_pilot_createpost.CreatePostInput) => {
			sent.push(post);
		}
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await expect
		.element(screen.getByRole('combobox', { name: 'Character', exact: true }))
		.toHaveValue(card.uri);
	await expect.element(editor).toHaveValue('');
	await editor.fill(savedText);
	expect(sent).toEqual([]);
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect
		.poll(() => sent)
		.toMatchObject([{ ...destination, character: card.uri, body: savedText }]);
});

// A stale tab can receive a different account's card for the same record key.
// Falling back to an uncredited post would publish the wrong version too.
it.each(['a different owner', 'a switch during lookup'])(
	'requires a speaker choice after %s instead of silently dropping the character',
	async (cause) => {
		const card = speakerCard('Maren');
		vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
			if (!String(input).includes('getCharacter')) return Response.json(member);

			if (cause === 'a different owner')
				return Response.json({ ...card, uri: card.uri.replace(member.did, 'did:plc:other') });
			window.dispatchEvent(new Event('motet:stale-account'));

			return Response.json(card);
		});
		const linked = props();
		linked.data.requestedCharacter = card.uri;
		const screen = await showScene(linked);
		const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
		const post = screen.getByRole('button', { name: 'Post', exact: true });
		await expect.element(screen.getByText('Choose a speaker before posting.')).toBeVisible();

		if (cause === 'a different owner') {
			await expect.element(screen.getByText(/Could not load this character/)).toBeVisible();
		} else {
			// A saved account is not the active writer. Only a fresh match may unlock the choice.
			await expect.element(speaker).toBeDisabled();
			notifyAccounts([{ ...member, did: 'did:plc:other' }, member]);
			await expect.element(speaker).toBeDisabled();
			notifyAccounts([member]);
		}

		await expect.element(speaker).toBeEnabled();
		await expect.element(screen.getByRole('option', { name: card.name })).not.toBeInTheDocument();
		await screen.getByRole('textbox', { name: 'Write a post' }).fill(savedText);
		await expect.element(post).toBeDisabled();
		await speaker.selectOptions('');
		await expect.element(post).toBeEnabled();
	}
);

// On reload a fresh TID would duplicate a post with a lost response. Reusing the
// original after switching to OOC would instead publish under a stale character.
it('resumes the same operation and character after a lost response, but not after changing lane', async () => {
	const card = speakerCard('Maren');
	const { uri } = card;
	const alternate = speakerCard('Bea');
	const attempts: at_motet_pilot_createpost.CreatePostInput[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		if (String(input).includes('auth.getSession')) return Response.json(member);

		if (String(input).includes('listCharacters')) return Response.json({ characters: [card] });

		if (String(input).endsWith(`getCharacter?rkey=${alternate.rkey}`))
			return Response.json(alternate);

		if (String(input).includes('getCharacter')) return new Response(null, { status: 404 });

		attempts.push(JSON.parse(String(init?.body)));
		throw new Error('Lost response');
	});

	const first = await showScene(props());
	await first.getByRole('button', { name: 'Choose character' }).click();
	await first.getByRole('combobox', { name: 'Character', exact: true }).selectOptions(uri);
	await first.getByRole('textbox', { name: 'Write a post' }).fill(savedText);
	await first.getByRole('button', { name: 'Save draft' }).click();
	await first.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(first.getByText(/Lost response/)).toBeVisible();
	first.unmount();

	// A new link must not override a draft, even if its old card no longer exists.
	const linked = props();
	linked.data.requestedCharacter = alternate.uri;
	const second = await showScene(linked);
	const resume = second.getByRole('button', { name: 'Resume draft' });
	await expect.element(resume).toBeEnabled();
	await expect.element(second.getByRole('textbox', { name: 'Write a post' })).toHaveValue('');
	await expect.element(second.getByRole('button', { name: 'Post', exact: true })).toBeDisabled();
	await resume.click();
	await second.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(second.getByText(/Lost response/)).toBeVisible();
	expect(attempts[0]).toMatchObject({ ...destination, body: savedText, character: uri });
	expect(attempts[1]).toEqual(attempts[0]);
	await second.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await second.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.poll(() => attempts.length).toBe(3);
	expect(attempts[2].character).toBeUndefined();
	expect(attempts[2].op).not.toBe(attempts[0].op);
	await second.getByRole('button', { name: 'Discard saved copy' }).click();
	await expect
		.element(second.getByRole('button', { name: 'Discard saved copy' }))
		.not.toBeInTheDocument();
	expect(readDraft(destination)).toBeNull();
	await expect
		.element(second.getByRole('textbox', { name: 'Write a post' }))
		.toHaveValue(savedText);
});

// A navigation guard alone runs too late: revoking the session first would
// unmount the signed-in composer, even if the player then cancelled navigation.
it('cancelling sign-out preserves unsaved prose before any session change', async () => {
	const requests: string[] = [];
	vi.stubGlobal('confirm', () => false);
	vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => {
		if (String(input) === '/oauth/accounts' && !init?.method)
			return Promise.resolve(Response.json({ accounts: [member] }));
		requests.push(String(input));

		return Promise.reject(new TypeError('network down'));
	});

	const guard = await render(AccountGuard, { active: member.did });
	const account = await render(AccountBar, { session: member });
	const scene = await showScene(props());
	const editor = scene.getByRole('textbox', { name: 'Write a post' });
	await editor.fill(savedText);
	await account.getByRole('button', { name: 'Account menu' }).click();
	const signOut = account.getByRole('button', { name: 'Sign out', exact: true });
	await signOut.click();
	expect(requests).toEqual([]);
	await expect.element(editor).toHaveValue(savedText);
	scene.unmount();
	await signOut.click();
	await expect.element(guard.getByRole('alert')).toHaveTextContent('Could not sign out.');
	expect(requests).toEqual(['/oauth/sign-out']);
});

// Hiding every draft control after closure strands the only copy of a writer's
// work. Restoring the normal composer would incorrectly let them post it.
it.each(['closed', 'planned', 'unknown'])(
	'keeps saved drafts in a %s scene without requesting write grants',
	async (state) => {
		await saveCopy(savedText);
		const checked: (string | null)[] = [];
		vi.stubGlobal('fetch', () => Promise.resolve(Response.json(member)));
		vi.stubGlobal('confirm', () => true);

		const screen = await showScene(props(state), async (actor) => {
			checked.push(actor);

			return Response.json({ setCast: true, close: true });
		});

		await expect.element(screen.getByText(savedText)).not.toBeInTheDocument();
		await screen.getByRole('button', { name: 'View saved draft' }).click();
		await expect.element(screen.getByText(savedText)).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Post', exact: true }))
			.not.toBeInTheDocument();
		await screen.getByRole('button', { name: 'Discard saved copy' }).click();
		await expect.element(screen.getByText(savedText)).not.toBeInTheDocument();
		expect(readDraft(destination)).toBeNull();
		expect(checked).toEqual([]);
	}
);

// The read-only editor may show newer prose than the saved copy it offers to discard.
it('discarding the saved draft after cast removal preserves unsaved edits', async () => {
	const writer = { did: 'did:plc:writer', handle: 'writer.example.test' };
	const initial = props('open', [member.did, writer.did]);
	const removed = props();
	initial.data.session = writer;
	removed.data.session = writer;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('auth.getSession') ? writer : [])
	);
	vi.stubGlobal('confirm', () => true);
	const screen = await showScene(initial);
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await editor.fill(savedText);
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.element(screen.getByText('Draft saved in this browser.')).toBeVisible();
	const revision = 'Beyond the windmill.';
	await editor.fill(revision);
	await screen.rerender(removed);
	await expect.element(editor).not.toBeInTheDocument();
	const discard = screen.getByRole('button', { name: 'Discard saved copy' });
	await discard.click();
	await expect.element(discard).not.toBeInTheDocument();
	expect(readDraft({ ...destination, author: writer.did })).toBeNull();
	await expect.element(screen.getByText(revision)).toBeVisible();
});

// Removing a corrupt copy by key alone would also delete a later repair by
// another tab. The user must confirm deletion of the exact bad version.
it('a broken saved draft can be discarded but a newer repair survives', async () => {
	await saveCopy(savedText);
	const key = draftKey(destination);
	const repaired = localStorage.getItem(key);

	if (!repaired) throw new Error('Missing saved draft.');
	localStorage.setItem(key, '{');
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json(member)));
	vi.stubGlobal('confirm', () => true);
	const screen = await showScene(props());
	const resume = screen.getByRole('button', { name: 'Resume draft' });
	const discard = screen.getByRole('button', { name: 'Discard saved copy' });
	await resume.click();
	await expect.element(discard).toBeVisible();
	localStorage.setItem(key, repaired);
	await discard.click();
	await expect.element(screen.getByText(/changed in another tab/)).toBeVisible();
	expect(readDraft(destination)?.draft.body).toBe(savedText);
	localStorage.setItem(key, '{');
	await resume.click();
	await discard.click();
	await expect.element(screen.getByRole('button', { name: 'Save draft' })).toBeVisible();
	expect(localStorage.getItem(key)).toBeNull();
});

// A mutable saved request would silently change the original operation when
// only its modifier changes. Removing the roll must send no roll at all.
it('pins a saved roll on retry but gives roll-only edits a new operation', async () => {
	const roll = { count: 2, sides: 8, modifier: 4 };
	const op = nextTid();
	await changeDraft(
		destination,
		null,
		{ op, body: savedText, register: 'in-character', roll },
		new AbortController().signal
	);
	const sent: at_motet_pilot_createpost.CreatePostInput[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		if (String(input).includes('auth.getSession')) return Response.json(member);

		sent.push(JSON.parse(String(init?.body)));
		throw new Error('Lost response');
	});
	const screen = await showScene(props());
	await screen.getByRole('button', { name: 'Resume draft' }).click();
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	await post.click();
	await expect.element(screen.getByText(/Lost response/)).toBeVisible();
	await screen.getByRole('spinbutton', { name: 'Modifier' }).fill('-2');
	await post.click();
	await expect.poll(() => sent.length).toBe(2);
	expect(sent[0]).toMatchObject({ op, roll });
	expect(sent[1].roll).toEqual({ ...roll, modifier: -2 });
	expect(sent[1].op).not.toBe(op);
	await screen.getByRole('button', { name: 'Remove roll' }).click();
	await post.click();
	await expect.poll(() => sent.length).toBe(3);
	expect(sent[2].roll).toBeUndefined();
	expect(sent[2].op).not.toBe(sent[1].op);
	expect(readDraft(destination)?.draft.roll).toEqual(roll);
});

// Browser storage is untrusted. A stored result must not become an author claim.
it('refuses to restore injected faces or an invalid request from a public draft', () => {
	const draft = { ...destination, op: nextTid(), body: savedText, register: 'out-of-character' };
	const request = { count: 1, sides: 20, modifier: 0 };

	for (const roll of [null, { ...request, faces: [20], total: 20 }, { ...request, count: 0 }]) {
		localStorage.setItem(draftKey(destination), JSON.stringify({ ...draft, roll }));
		expect(() => readDraft(destination)).toThrow(UnreadableDraft);
	}
});

// A forged draft must not silently notify a different account or strip the reply while retrying the same op.
it('rejects injected reply fields and non-post references before restoring a draft', () => {
	const draft = { ...destination, op: nextTid(), body: savedText, register: 'out-of-character' };
	const target = { uri: `at://${member.did}/at.motet.pilot.post/${nextTid()}`, cid: 'bafy-post' };

	for (const reply of [
		null,
		{ ...target, author: member.did },
		{ ...target, cid: '' },
		{ ...target, uri: target.uri.replace('.post/', '.character/') }
	]) {
		localStorage.setItem(draftKey(destination), JSON.stringify({ ...draft, reply }));
		expect(() => readDraft(destination)).toThrow(UnreadableDraft);
	}
});
