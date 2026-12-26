import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { page, userEvent } from 'vitest/browser';
import '../../../../app.css';
import { render } from 'vitest-browser-svelte';
import { afterEach, expect, it, vi } from 'vitest';
import Home from '../../../+page.svelte';
import Index from './+page.svelte';
import Reader from './[scene]/+page.svelte';
import { readPlaces, setPlace } from './reading.js';
import { changeDraft, draftKey, readDraft } from './[scene]/public-draft.js';

const world = { did: 'did:plc:world', displayName: 'The Marches' };
const alice = { did: 'did:plc:alice', handle: 'alice.example.net' };
const bob = { did: 'did:plc:bob', handle: 'bob.example.net' };

const scene = {
	uri: 'at://did:plc:world/at.motet.pilot.scene/gate',
	cid: 'bafy-scene',
	value: {
		$type: 'at.motet.pilot.scene',
		title: 'The old gate',
		state: 'closed',
		cast: [alice.did],
		openedBy: alice.did
	}
};

function post(seq: number) {
	return {
		admission: { uri: `at://did:plc:world/at.motet.pilot.admission/${seq}`, cid: `a${seq}` },
		uri: `at://did:plc:bob/at.motet.pilot.post/${seq}`,
		cid: `p${seq}`,
		author: bob.did,
		place: { epoch: 4, seq },
		value: {
			$type: 'at.motet.pilot.post',
			register: 'in-character',
			body: `The tide rises ${seq}`,
			createdAt: '2026-01-02T00:00:00Z'
		}
	};
}

const safety = {
	revision: 'v1',
	muted: [],
	blocked: [],
	words: [],
	content: 'warn',
	spoilers: 'warn'
};

const layout = {
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false
};

const homeData = {
	offerSignup: false,
	memberPlayEnabled: false,
	yours: null,
	discover: { worlds: [] }
};

const props = {
	params: { world: world.did, scene: 'gate' },
	form: null,
	data: {
		...layout,
		world,
		session: alice,
		sceneKey: 'gate',
		returnTo: '/w/did:plc:world/play/gate',
		scenePage: { world, scene, posts: [post(99)], cursor: '4:99' }
	}
};

const update = { timeout: 1000 };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
	localStorage.clear();
});

// Layout applies to the actual opening post, not the top of every page. The file
// download uses the visible body's text and must keep the original whitespace.
it('lays out IC paragraphs without styling OOC, interpreting markup or altering post text', async () => {
	const body = 'Out on the quay,  waves rose.\nA bell.\n\n<em>Nothing</em> stirred.';
	const entries = [post(0), post(1), post(2)];

	for (const entry of entries) entry.value.body = body;
	entries[2].value.register = 'out-of-character';

	const reader = await render(Reader, {
		...props,
		data: { ...props.data, session: null, scenePage: { world, scene, posts: entries } }
	});

	const stream = reader.getByRole('region', { name: 'Admitted posts' }).element();
	stream.setAttribute('data-paragraphs', 'indented');
	stream.setAttribute('data-dropcap', 'on');
	const posts = Array.from(stream.querySelectorAll('.m-post__body'));
	expect(posts.map((item) => item.textContent)).toEqual([body, body, body]);
	expect(stream.querySelector('em')).toBeNull();
	const [opening, following, aside] = posts;
	const [first, second] = opening.querySelectorAll('p');
	expect(first.textContent).toBe('Out on the quay,  waves rose.\nA bell.');
	expect(second.textContent).toBe('<em>Nothing</em> stirred.');
	expect(getComputedStyle(first, '::first-letter').float).toBe('left');
	expect(getComputedStyle(following.querySelectorAll('p')[0], '::first-letter').float).toBe('none');
	expect(parseFloat(getComputedStyle(second).textIndent)).toBeGreaterThan(0);
	expect(aside.querySelector('p')).toBeNull();
	stream.setAttribute('data-paragraphs', 'spaced');
	stream.setAttribute('data-dropcap', 'off');
	expect(getComputedStyle(first, '::first-letter').float).toBe('none');
	expect(parseFloat(getComputedStyle(second).textIndent)).toBe(0);
});

// Styling a word must not let a player get a muted phrase onto the screen.
it('checks the displayed words of a formatted post before revealing them', async () => {
	const first = post(0);
	first.value.body = '*North* gate';
	vi.stubGlobal('fetch', async () => Response.json({ ...safety, words: ['north gate'] }));

	const reader = await render(Reader, {
		...props,
		data: { ...props.data, scenePage: { world, scene, posts: [first] } }
	});

	await expect.element(reader.getByText('Muted word')).toBeVisible();
	await expect.element(reader.getByRole('article')).not.toBeInTheDocument();
	await reader.getByRole('button', { name: 'Show', exact: true }).click();
	await expect.element(reader.getByRole('article')).toHaveTextContent('North gate');
});

// A missed tab notification must not let newly loaded posts use an old block list.
// Fetching settings for every post would also keep interrupting the reader.
it('checks each public batch before showing new prose and reapplies blocks to earlier posts', async () => {
	const pending = Promise.withResolvers<Response>();
	let checks = 0;
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
		if (String(input).includes('moderationSafety')) {
			checks++;

			return checks === 1 ? Response.json(safety) : pending.promise;
		}

		return Response.json({ world, scene, posts: [post(100), post(101)] });
	});
	const reader = await render(Reader, props);
	const first = reader.getByText('The tide rises 99');
	await expect.element(first).toBeVisible();
	await reader.getByRole('button', { name: 'Load more posts' }).click();
	await expect.poll(() => checks).toBe(2);
	await expect.element(first).toBeVisible();
	await expect.element(reader.getByText('The tide rises 100')).not.toBeInTheDocument();
	pending.resolve(Response.json({ ...safety, revision: 'v2', blocked: [bob.did] }));
	await expect.poll(() => reader.getByText('Hidden by safety settings').elements().length).toBe(3);
	await expect.element(reader.getByRole('article')).not.toBeInTheDocument();
});

// Invalidating the rows must hide the excerpt immediately, without losing the player's
// own note or making an uncertain delivery a new report when they choose to retry.
it('keeps only the pinned report across safety checks, even when the new filters hide the post', async () => {
	const pending = Promise.withResolvers<Response>();
	const attempts: object[] = [];
	let checks = 0;
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input.includes('moderationSafety')) {
			checks++;

			if (checks === 1) return Response.json(safety);

			return checks === 2
				? pending.promise
				: Response.json({ ...safety, revision: 'v3', blocked: [bob.did] });
		}

		attempts.push(JSON.parse(String(init.body)));

		return Response.error();
	});
	const reader = await render(Reader, props);
	await reader.getByRole('button', { name: 'Report post' }).click();
	const dialog = reader.getByRole('dialog', { name: 'Report this post' });
	await expect.element(dialog).toHaveTextContent('The tide rises 99');
	const note = dialog.getByRole('textbox');
	await note.fill('Keep this private');
	await dialog.getByRole('radio', { name: /rules/ }).click();
	await dialog.getByRole('checkbox', { name: 'Send only to Motet moderation' }).click();
	const send = dialog.getByRole('button', { name: 'Send report' });
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(send).toBeDisabled();
	expect(document.body.textContent).not.toContain('The tide rises 99');
	pending.resolve(Response.json({ ...safety, revision: 'v2', words: ['unrelated'] }));
	await expect.element(send).toBeEnabled();
	await expect.element(note).toHaveValue('Keep this private');
	await send.click();
	const retry = dialog.getByRole('button', { name: 'Retry report' });
	await expect.element(retry).toBeVisible();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.poll(() => document.body.textContent).toContain('Hidden by safety settings');
	expect(document.body.textContent).not.toContain('The tide rises 99');
	await expect.element(note).toHaveValue('Keep this private');
	expect(attempts).toHaveLength(1);
	await retry.click();
	await expect
		.poll(() => attempts)
		.toEqual([
			{
				actor: alice.did,
				subject: bob.did,
				action: 'report',
				recipient: 'motet',
				uri: post(99).uri,
				cid: 'p99',
				reason: 'rules',
				op: expect.any(String),
				note: 'Keep this private'
			},
			attempts[0]
		]);
	expect(JSON.stringify(localStorage)).not.toContain('Keep this private');
});

// A fresh safety result must not restore a prior account's sensitive report after an outage or switch.
it('discards an open post report when a safety check fails, even after recovery', async () => {
	let available = true;
	vi.stubGlobal('fetch', async () => (available ? Response.json(safety) : Response.error()));
	const reader = await render(Reader, props);
	const report = reader.getByRole('button', { name: 'Report post' });
	const dialog = reader.getByRole('dialog', { name: 'Report this post' });
	await report.click();
	await dialog.getByRole('textbox').fill('Sensitive note');
	available = false;
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.element(dialog).not.toBeInTheDocument();
	available = true;
	await reader.getByRole('button', { name: 'Try again' }).click();
	await expect.element(report).toBeVisible();
	await expect.element(dialog).not.toBeInTheDocument();
	await report.click();
	await expect.element(dialog.getByRole('textbox')).toHaveValue('');
});

// A reader returning to this tab must not see the previous player's report.
it('discards an open post report on a change of player', async () => {
	vi.stubGlobal('fetch', async () => Response.json(safety));
	const reader = await render(Reader, props);
	const report = reader.getByRole('button', { name: 'Report post' });
	const dialog = reader.getByRole('dialog', { name: 'Report this post' });
	await report.click();
	await dialog.getByRole('textbox').fill('Only for Alice');
	await reader.rerender({ data: { ...props.data, session: bob } });
	await expect.element(dialog).not.toBeInTheDocument();
	await reader.rerender(props);
	await expect.element(report).toBeVisible();
	await expect.element(dialog).not.toBeInTheDocument();
});

// Page indices can skip gaps, and persisting the response leaks scene and post text.
it('saves an admitted place beyond page one and resumes it from the index and a live Home title', async () => {
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
		if (String(input).includes('moderationSafety')) return Response.json(safety);

		const query = new URL(String(input), location.origin).searchParams;
		const cursor = query.get('cursor');

		if (cursor === '4:99') return Response.json({ world, scene, posts: [post(203)] });

		if (cursor === '4:202' && query.get('limit') === '2') {
			return Response.json({
				world,
				scene: { ...scene, value: { ...scene.value, title: 'The rebuilt gate' } },
				posts: [post(203), post(250)]
			});
		}

		return new Response(null, { status: 404 });
	});

	const reader = await render(Reader, props);
	await reader.getByRole('button', { name: 'Load more posts' }).click();
	const later = reader.getByRole('article').filter({ hasText: 'The tide rises 203' });
	await later.getByRole('button', { name: 'Save place' }).click();
	await expect.element(later.getByRole('button', { name: 'Place saved' }), update).toBeVisible();
	const storage = JSON.stringify(localStorage);
	expect(storage).not.toContain('The tide rises');
	expect(storage).not.toContain('The old gate');
	await reader.unmount();

	const path = '/w/did%3Aplc%3Aworld/play/gate?from=4:203';

	const index = await render(Index, {
		params: { world: world.did },
		form: null,
		data: {
			...layout,
			session: alice,
			world,
			listing: { scenes: [scene] },
			returnTo: '/w/did:plc:world/play'
		}
	});

	await expect
		.element(index.getByRole('link', { name: /Resume at place 204/ }), update)
		.toHaveAttribute('href', path);
	await index.unmount();

	const home = await render(Home, { data: { ...homeData, session: alice } });
	await expect
		.element(home.getByRole('link', { name: /The rebuilt gate.*Later posts/ }), update)
		.toHaveAttribute('href', path);
	await home.rerender({ data: { ...homeData, session: bob } });
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
	await home.rerender({ data: { ...homeData, session: alice } });
	await expect.element(home.getByRole('link', { name: /The rebuilt gate/ }), update).toBeVisible();
	await home.rerender({ data: { ...homeData, session: null } });
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
});

// A stale link must not show a removed title or fall back to another scene's labels.
it('allows removal of unavailable scenes without rendering an unverified link', async () => {
	setPlace(alice.did, world.did, 'missing', { epoch: 2, seq: 0 });
	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(String(input).includes('moderationSafety') ? safety : props.data.scenePage)
	);
	const home = await render(Home, { data: { ...homeData, session: alice } });
	await expect.element(home.getByText('Scene unavailable.'), update).toBeVisible();
	await expect.element(home.getByRole('link', { name: /gate/ }), update).not.toBeInTheDocument();
	await home.getByRole('button', { name: 'Remove' }).click();
	await expect
		.element(home.getByRole('heading', { name: 'Continue' }), update)
		.not.toBeInTheDocument();
	expect(readPlaces(alice.did)).toEqual([]);
});

// Optimistically moving the saved marker after a quota failure loses the reader's place.
it('keeps the previous saved place visible when storage fails', async () => {
	vi.stubGlobal('fetch', async () => Response.json(safety));
	setPlace(alice.did, world.did, 'gate', { epoch: 3, seq: 0 });
	const reader = await render(Reader, props);
	vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
		throw new DOMException('Full', 'QuotaExceededError');
	});
	await reader.getByRole('button', { name: 'Save place' }).click();
	await expect.element(reader.getByRole('alert'), update).toBeVisible();
	await expect
		.element(reader.getByRole('link', { name: /Resume at place 1 · epoch 3/ }), update)
		.toBeVisible();
});

// Untrusted keys must not route outside public play; updating must not evict other scenes early.
it('rejects malformed entries and keeps one position per scene in the last six saved', () => {
	const noise = { world: world.did, scene: '..', epoch: 0, seq: 2 };
	localStorage.setItem(
		`motet.publicPlaces.v1:${alice.did}`,
		JSON.stringify([noise, null, { ...noise, scene: 'gate', seq: -1 }])
	);
	expect(readPlaces(alice.did)).toEqual([]);

	for (let i = 0; i < 7; i++) {
		setPlace(alice.did, world.did, `s${i}`, { epoch: 0, seq: i });
	}

	setPlace(alice.did, world.did, 's1', { epoch: 1, seq: 42 });
	expect(readPlaces(alice.did).map((mark) => mark.seq)).toEqual([42, 6, 5, 4, 3, 2]);
});

const open = {
	...props.data,
	scenePage: {
		...props.data.scenePage,
		scene: { ...scene, value: { ...scene.value, state: 'open' } },
		posts: [post(6), post(7)]
	}
};

const destination = { author: alice.did, world: world.did, scene: 'gate' };
const quoted = '“The tide rises 7”\n\n*Ready.*';
const reply = { uri: post(7).uri, cid: 'p7' };

function postReplies(...responses: Response[]) {
	const attempts: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('auth.getSession')) return Response.json(alice);

		if (url.includes('moderationSafety')) return Response.json(safety);

		if (url.includes('getSceneControls')) return Response.json({ setCast: false, close: false });

		if (!url.includes('createPost')) throw new Error('Unexpected request');
		attempts.push(String(init?.body));
		const response = responses.shift();

		if (!response) throw new Error('Lost response');

		return response;
	});

	return attempts;
}

// The scene read can see an archive before getWorld. Don't unmount the editor or
// disable author withdrawal when suppressing replies to the newly read page.
it('keeps unsent prose and author actions when paging reveals the World was archived', async () => {
	const own = { ...post(8), author: alice.did, uri: `at://${alice.did}/at.motet.pilot.post/8` };
	vi.stubGlobal('fetch', async (input: string) => {
		if (input.includes('moderationSafety')) return Response.json(safety);

		return Response.json({
			world: { ...world, config: { archived: true } },
			scene: open.scenePage.scene,
			posts: [own]
		});
	});
	const reader = await render(Reader, { ...props, data: open });
	const editor = reader.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('My unsent draft');
	await reader.getByRole('button', { name: 'Load more posts' }).click();
	const last = reader.getByRole('article').filter({ hasText: 'The tide rises 8' });
	await expect.element(last.getByRole('button', { name: 'Delete post' })).toBeVisible();
	await expect.element(editor).not.toBeInTheDocument();
	await expect.element(reader.getByText('My unsent draft')).toBeVisible();
	await last.getByRole('button', { name: 'Post actions' }).click();
	await expect.element(last.getByRole('button', { name: /Reply|Quote/ })).not.toBeInTheDocument();
	expect(readDraft(destination)).toBeNull();
});

// Expanding the editor could lose the link or save the quoted prose without consent.
it('keeps an exact reply through expansion and saves only when asked', async () => {
	await page.viewport(390, 844);
	const attempts = postReplies();
	const first = await render(Reader, { ...props, data: open });
	await expect.element(first.getByText('The tide rises 7')).toBeVisible();
	const editor = first.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('Ready.');
	await userEvent.keyboard('{Control>}a{/Control}{Control>}b{/Control}');
	await expect.element(editor).toHaveValue('*Ready.*');
	const parent = first.getByRole('article').filter({ hasText: 'The tide rises 7' });
	await parent.getByRole('button', { name: 'Post actions' }).click();
	await parent
		.getByRole('group', { name: 'Post actions' })
		.getByRole('button', { name: 'Quote' })
		.click();
	await expect.element(editor).toHaveValue(quoted);
	await first.getByRole('button', { name: 'Full editor', exact: true }).click();
	await userEvent.keyboard('{Escape}');
	await expect.element(editor).toHaveValue(quoted);
	await expect
		.element(first.getByRole('button', { name: 'Full editor', exact: true }))
		.toBeVisible();
	expect(JSON.stringify(localStorage)).not.toContain('Ready');
	await first.getByRole('button', { name: 'Save draft' }).click();
	await expect.poll(() => readDraft(destination)?.draft).toMatchObject({ body: quoted, reply });
	expect(attempts).toEqual([]);
});

// A saved retry must survive a lost response and reload. Replacing the key only in
// memory would bring back the cancelled attempt and risk a second publication.
it('replaces a cancelled saved reply only on request and reuses the replacement after reload', async () => {
	const op = '3jzfcijpj2z2a';

	const original = await changeDraft(
		destination,
		null,
		{ op, body: quoted, reply, register: 'in-character' },
		new AbortController().signal
	);

	const sent = postReplies(
		Response.json({ error: 'PublicPostingClosed' }, { status: 409 }),
		Response.json({ error: 'PublicPostNotSent' }, { status: 409 }),
		Response.json({ error: 'PublicPostNotSent' }, { status: 503 }),
		Response.json({ error: 'PublicPostQueued' }, { status: 503 })
	);

	const first = await render(Reader, { ...props, data: open });
	await first.getByRole('button', { name: 'Resume draft' }).click();
	const send = first.getByRole('button', { name: 'Post', exact: true });
	await send.click();
	await expect.element(first.getByText(/Posting is closed.*reopen/)).toBeVisible();
	await send.click();
	const prepare = first.getByRole('button', { name: 'Prepare new attempt' });
	await expect.element(prepare).toBeEnabled();
	expect(readDraft(destination)).toEqual(original);
	await prepare.click();
	await expect.element(send).toBeEnabled();
	expect(sent).toEqual([sent[0], sent[0]]);
	expect(JSON.parse(sent[0])).toMatchObject({ op, body: quoted, reply });
	const saved = readDraft(destination);
	expect(saved?.draft).toMatchObject({ body: quoted, reply });
	expect(saved?.draft.op).not.toBe(op);
	await send.click();
	await expect.element(send).toBeEnabled();
	expect(JSON.parse(sent[2])).toEqual({ ...JSON.parse(sent[0]), op: saved?.draft.op });
	await first.unmount();
	const second = await render(Reader, { ...props, data: open });
	await second.getByRole('button', { name: 'Resume draft' }).click();
	await second.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.poll(() => sent.length).toBe(4);
	expect(sent[3]).toBe(sent[2]);
	await expect
		.element(second.getByText(/still queued.*retry automatically.*Don’t post it again/))
		.toBeVisible();
	expect(readDraft(destination)).toEqual(saved);
});

// A second tab can retry the same draft while the first is temporarily in OOC.
// Returning to IC must not let the first tab mint a third key for the same reply.
it.each(['before', 'after'])(
	'blocks a duplicate retry when another tab replaces the draft during a lane change %s sending',
	async (when) => {
		const draft = { op: '3jzfcijpj2z2a', body: quoted, reply, register: 'in-character' };
		const signal = new AbortController().signal;
		const original = await changeDraft(destination, null, draft, signal);
		const sent = postReplies(Response.json({ error: 'PublicPostNotSent' }, { status: 409 }));
		const reader = await render(Reader, { ...props, data: open });
		await reader.getByRole('button', { name: 'Resume draft' }).click();
		const send = reader.getByRole('button', { name: 'Post', exact: true });
		const prepare = reader.getByRole('button', { name: 'Prepare new attempt' });

		if (when === 'after') {
			await send.click();
			await expect.element(prepare).toBeEnabled();
		}

		const lane = reader.getByRole('combobox', { name: 'Posting as' });
		await lane.selectOptions('out-of-character');
		await expect.element(send).toBeEnabled();

		const replacement = await changeDraft(
			destination,
			original,
			{ ...draft, op: '3jzfcijpj2z2b' },
			signal
		);

		window.dispatchEvent(new StorageEvent('storage', { key: draftKey(destination) }));
		await lane.selectOptions('in-character');

		if (when === 'before') await send.click();
		await expect.element(prepare).toBeDisabled();
		await expect.element(send).not.toBeInTheDocument();
		await expect.element(reader.getByRole('textbox', { name: 'Write a post' })).toHaveValue(quoted);
		expect(sent).toHaveLength(1);
		expect(JSON.parse(sent[0])).toMatchObject(draft);
		expect(readDraft(destination)).toEqual(replacement);
	}
);

// Retrying a saved reply must not send a duplicate. Unlinking changes the operation.
it('resumes the exact quoted version and only changes the operation on unlink', async () => {
	await page.viewport(390, 844);
	const attempts = postReplies();
	const op = '3jzfcijpj2z2a';
	await changeDraft(
		destination,
		null,
		{ op, body: quoted, reply, register: 'in-character' },
		new AbortController().signal
	);

	const second = await render(Reader, { ...props, data: open });
	await second.getByRole('button', { name: 'Resume draft' }).click();
	const send = second.getByRole('button', { name: 'Post', exact: true });
	await send.click();
	await expect.element(second.getByText(/Lost response/)).toBeVisible();
	expect(JSON.parse(attempts[0])).toMatchObject({ op, body: quoted, reply });
	await send.click();
	await expect.poll(() => attempts.length).toBe(2);
	expect(JSON.parse(attempts[1])).toEqual(JSON.parse(attempts[0]));
	await second.getByRole('button', { name: 'Remove reply' }).click();
	await send.click();
	await expect.poll(() => attempts.length).toBe(3);
	expect(JSON.parse(attempts[2]).reply).toBeUndefined();
	expect(JSON.parse(attempts[2]).op).not.toBe(JSON.parse(attempts[0]).op);
});

// Exporting the AppView response would leak a blocked post. Reusing the composer would leak Alice’s text to Bob.
it('exports only revealed posts and resets the editor and action menu on an account change', async () => {
	await page.viewport(1280, 920);
	const item = { ...post(6), author: 'did:plc:hidden' };
	const muted = { ...post(5), author: 'did:plc:muted' };

	const shared = {
		...open.scenePage.scene,
		value: { ...open.scenePage.scene.value, cast: [alice.did, bob.did] }
	};

	const visible = post(7);
	visible.value.body = 'The *tide* rises 7';

	const data = {
		...open,
		scenePage: { ...open.scenePage, scene: shared, posts: [muted, item, visible] }
	};

	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(
			String(input).includes('/oauth/players')
				? [bob, alice]
				: { ...safety, blocked: [item.author], muted: [muted.author] }
		)
	);
	const reader = await render(Reader, { ...props, data });
	await expect.element(reader.getByRole('article')).toHaveTextContent('The tide rises 7');
	await expect.element(reader.getByText('The tide rises 6')).not.toBeInTheDocument();
	const hidden = reader.getByText('The tide rises 5');
	await expect.element(hidden).not.toBeInTheDocument();
	await reader.getByRole('button', { name: 'Show', exact: true }).click();
	await expect.element(hidden).toBeVisible();
	await reader.getByRole('button', { name: 'Hide', exact: true }).click();
	await expect.element(hidden).not.toBeInTheDocument();
	const create = vi.spyOn(URL, 'createObjectURL');
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
	await reader.getByRole('button', { name: 'Scene actions' }).click();
	await reader.getByRole('button', { name: 'Save as a file' }).click();
	const blob = create.mock.calls[0]?.[0];

	if (!(blob instanceof Blob)) throw new Error('Expected a scene file.');
	const file = await blob.text();
	expect(file).toContain(visible.value.body);
	expect(file).not.toContain('The tide rises 6');
	expect(file).not.toContain('The tide rises 5');
	const editor = reader.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('Do not share this.');
	await reader.getByRole('button', { name: 'Post actions' }).click();
	await reader.getByRole('button', { name: 'Mark unread from here' }).click();
	expect(readPlaces(alice.did)).toEqual([{ world: world.did, scene: 'gate', epoch: 4, seq: 7 }]);
	await reader.getByRole('button', { name: 'Post actions' }).click();
	await reader.rerender({ data: { ...data, session: bob } });
	await expect.element(reader.getByRole('group', { name: 'Post actions' })).not.toBeInTheDocument();
	await expect.element(editor).toHaveValue('');
	expect(readPlaces(bob.did)).toEqual([]);
});
