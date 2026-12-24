import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { page, userEvent } from 'vitest/browser';
import '../../../../app.css';
import { render } from 'vitest-browser-svelte';
import { afterEach, expect, it, vi } from 'vitest';
import Home from '../../../+page.svelte';
import Index from './+page.svelte';
import Reader from './[scene]/+page.svelte';
import { readPlaces, setPlace } from './reading.js';
import { changeDraft, readDraft } from './[scene]/public-draft.js';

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
		sceneControls: null,
		sceneControlsUnavailable: false,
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

function losePostReplies() {
	const attempts: string[] = [];
	vi.stubGlobal('fetch', async (input: RequestInfo | URL, init?: RequestInit) => {
		const url = String(input);

		if (url.includes('auth.getSession')) return Response.json(alice);

		if (url.includes('moderationSafety')) return Response.json(safety);

		if (url.includes('createPost')) attempts.push(String(init?.body));
		throw new Error('Lost response');
	});

	return attempts;
}

// Expanding the editor could lose the link or save the quoted prose without consent.
it('keeps an exact reply through expansion and saves only when asked', async () => {
	await page.viewport(390, 844);
	const attempts = losePostReplies();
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

// Retrying a saved reply must not send a duplicate. Unlinking changes the operation.
it('resumes the exact quoted version and only changes the operation on unlink', async () => {
	await page.viewport(390, 844);
	const attempts = losePostReplies();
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

	const data = {
		...open,
		scenePage: { ...open.scenePage, scene: shared, posts: [muted, item, post(7)] }
	};

	vi.stubGlobal('fetch', async (input: RequestInfo | URL) =>
		Response.json(
			String(input).includes('/oauth/players')
				? [bob, alice]
				: { ...safety, blocked: [item.author], muted: [muted.author] }
		)
	);
	const reader = await render(Reader, { ...props, data });
	await expect.element(reader.getByText('The tide rises 7')).toBeVisible();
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
	expect(file).toContain('The tide rises 7');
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
