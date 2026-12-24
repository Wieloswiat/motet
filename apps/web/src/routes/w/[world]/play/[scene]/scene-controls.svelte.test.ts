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
import ScenePage from './+page.svelte';
import PublicComposer from './PublicComposer.svelte';
import type { PageProps } from './$types';

afterEach(() => {
	vi.unstubAllGlobals();
	window.localStorage.clear();
});

const localUpdate = { timeout: 1000 };
const world = { did: 'did:plc:world', displayName: 'A public World' };
const member = { did: 'did:plc:opener', handle: 'opener.example.test' };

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

function props(
	controls: { setCast: boolean; close: boolean } | null,
	state = 'open',
	cast = [member.did],
	turnDays?: number
): PageProps {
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
			sceneControls: controls,
			sceneControlsUnavailable: controls === null,
			scenePage: {
				world,
				posts: [],
				scene: sceneRecord(state, cast, turnDays)
			}
		}
	};
}

const ordered = () => props(null, 'open', [member.did], 7);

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
	const screen = await render(ScenePage, anonymous);
	await screen.rerender(props(null));
	await screen.rerender(props(null, 'closed', [member.did], 7));
	await screen.rerender(props(null, 'open', [member.did], 8));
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

	const screen = await render(ScenePage, ordered());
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

	const screen = await render(
		ScenePage,
		props({ setCast: true, close: false }, 'open', [member.did, other, unavailable], 7)
	);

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

	const screen = await render(
		ScenePage,
		props({ setCast: true, close: true }, 'open', [member.did], 7)
	);

	await screen.getByRole('button', { name: 'View saved draft' }).click();
	await expect.element(screen.getByText(savedText)).toBeVisible();
	await expect.element(screen.getByText('Archived', { exact: true })).toBeVisible();
	await expect.element(screen.getByRole('status').filter({ hasText: member.handle })).toBeVisible();

	for (const name of ['Pass this turn', 'Edit cast', 'Close scene', 'Post']) {
		await expect.element(screen.getByRole('button', { name, exact: true })).not.toBeInTheDocument();
	}

	expect(readDraft(destination)?.draft.body).toBe(savedText);
});

// World archive outranks a stale scene version. Another scene's reply cannot close this editor.
it('accepts only a matching archive hint without exposing turns for a newer cast', async () => {
	const archived = { ...turn, archived: true, canPass: false, sceneCid: 'new-cast' };
	replies(
		Response.json({ ...archived, world: 'did:plc:elsewhere' }),
		Response.json({ ...archived, scene: 'scene2' }),
		Response.json(archived)
	);

	const screen = await render(
		ScenePage,
		props({ setCast: true, close: true }, 'open', [member.did], 7)
	);

	const refresh = screen.getByRole('button', { name: 'Refresh turn' });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	await refresh.click();
	await expect.element(refresh).toBeVisible();
	await editor.fill('My unfinished reply');
	await refresh.click();
	await expect.element(screen.getByText('Archived', { exact: true })).toBeVisible();
	await expect.element(screen.getByText('My unfinished reply')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Reload scene' })).toBeVisible();
	await expect
		.element(screen.getByRole('status').filter({ hasText: member.handle }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: /Edit cast|Close scene|^Post$/ }))
		.not.toBeInTheDocument();
});

// A denied pass cannot keep the old deadline, offer another write or start consent.
it('clears member state on refusal and asks before renewing a missing grant', async () => {
	const requests = replies(
		Response.json(turn),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await render(ScenePage, ordered());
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
		const screen = await render(ScenePage, ordered());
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

	const screen = await render(ScenePage, ordered());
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
		const screen = await render(ScenePage, props(controls));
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

		const screen = await render(ScenePage, props({ setCast: true, close: false }));
		await screen.getByRole('button', { name: 'Edit cast' }).click();
		expect(requests).toHaveLength(0);
		await screen.getByRole('button', { name: 'Choose from members' }).click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(screen.getByText(did)).not.toBeInTheDocument();
		await expect.element(screen.getByRole('combobox', { name: 'Add cast member' })).toBeEnabled();
		expect(requests).toEqual([{ action: 'status', world: world.did, actor: member.did }]);
	}
);

// The World keeps the existing order on edits. Move buttons would promise a change it ignores.
it('allows changes to an ordered cast without promising to reorder it', async () => {
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(url.includes('sceneTurn') ? turn : [])
	);

	const screen = await render(
		ScenePage,
		props({ setCast: true, close: false }, 'open', [member.did, 'did:plc:another'], 7)
	);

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

		if (url.includes('moderationSafety'))
			return Response.json({
				revision: 'v1',
				muted: [],
				blocked: [],
				words: [],
				content: 'warn',
				spoilers: 'warn'
			});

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

			return Response.json({ error: 'InvalidSwap' }, { status: 409 });
		}

		return Response.json([]);
	});

	const screen = await render(
		ScenePage,
		props({ setCast: true, close: false }, 'open', [member.did, removed])
	);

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
});

// An accidental session/opener fallback could expose mutations or the
// authenticated composer while an anonymous reader views the public scene.
it('anonymous readers can read a scene without seeing mutation or posting inputs', async () => {
	const anonymous = props(null);
	anonymous.data.session = null;
	const screen = await render(ScenePage, anonymous);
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
	const screen = await render(ScenePage, props({ setCast: true, close: true }, 'closed'));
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

	const screen = await render(ScenePage, props({ setCast: true, close: true }));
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
	const first = await render(ScenePage, props({ setCast: false, close: false }));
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

	const second = await render(ScenePage, props({ setCast: false, close: false }));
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
	const different = props(null, 'open', [member.did, other.did]);
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('auth.getSession') ? other : [])
	);
	different.data.session = other;
	const another = await render(ScenePage, different);
	await expect.element(another.getByRole('textbox', { name: 'Write a post' })).toBeVisible();
	await expect
		.element(another.getByRole('button', { name: 'Resume draft' }))
		.not.toBeInTheDocument();
	await another.unmount();
	expect(readDraft({ ...destination, author: other.did })).toBeNull();
	expect(readDraft({ ...destination, world: 'did:plc:other' })).toBeNull();
	expect(readDraft({ ...destination, scene: 'scene2' })).toBeNull();
	const stale = await render(ScenePage, props(null));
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

		return Response.json(props(null).data.scenePage);
	});

	const screen = await render(ScenePage, props(null));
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
		const linked = props(null);
		linked.data.requestedCharacter = card.uri;
		const screen = await render(ScenePage, linked);
		await expect.element(screen.getByText(/Could not load this character/)).toBeVisible();
		await screen.getByRole('textbox', { name: 'Write a post' }).fill(savedText);
		const post = screen.getByRole('button', { name: 'Post', exact: true });
		await expect.element(post).toBeDisabled();
		await screen.getByRole('combobox', { name: 'Character', exact: true }).selectOptions('');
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

	const first = await render(ScenePage, props(null));
	await first.getByRole('button', { name: 'Choose character' }).click();
	await first.getByRole('combobox', { name: 'Character', exact: true }).selectOptions(uri);
	await first.getByRole('textbox', { name: 'Write a post' }).fill(savedText);
	await first.getByRole('button', { name: 'Save draft' }).click();
	await first.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(first.getByText(/Lost response/)).toBeVisible();
	first.unmount();

	// A new link must not override a draft, even if its old card no longer exists.
	const linked = props(null);
	linked.data.requestedCharacter = alternate.uri;
	const second = await render(ScenePage, linked);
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
	const scene = await render(ScenePage, props(null));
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
it('shows a saved draft on request after closure without offering to publish it', async () => {
	await saveCopy(savedText);
	vi.stubGlobal('fetch', () => Promise.resolve(Response.json(member)));
	vi.stubGlobal('confirm', () => true);
	const screen = await render(ScenePage, props(null, 'closed'));
	await expect.element(screen.getByText(savedText)).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'View saved draft' }).click();
	await expect.element(screen.getByText(savedText)).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Post', exact: true }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Discard saved copy' }).click();
	await expect.element(screen.getByText(savedText)).not.toBeInTheDocument();
	expect(readDraft(destination)).toBeNull();
});

// The read-only editor may show newer prose than the saved copy it offers to discard.
it('discarding the saved draft after cast removal preserves unsaved edits', async () => {
	const writer = { did: 'did:plc:writer', handle: 'writer.example.test' };
	const initial = props(null, 'open', [member.did, writer.did]);
	const removed = props(null);
	initial.data.session = writer;
	removed.data.session = writer;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('auth.getSession') ? writer : [])
	);
	vi.stubGlobal('confirm', () => true);
	const screen = await render(ScenePage, initial);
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
	const screen = await render(ScenePage, props(null));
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
	const screen = await render(ScenePage, props(null));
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
