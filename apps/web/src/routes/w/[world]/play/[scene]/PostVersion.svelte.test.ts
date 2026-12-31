import { createRawSnippet } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import type {
	at_motet_pilot_editpost as edits,
	at_motet_pilot_querydefs as defs
} from '@motet/lexicons';
import { nextTid } from '#lib/tid.js';
import '../../../../../app.css';
import { decodePost } from '../records.js';
import ScenePost from './ScenePost.svelte';

const actor = 'did:web:alice.test';
const world = 'did:web:harbour.test';
const scene = 'pier';

const admission = (key: string) => ({
	uri: `at://${world}/at.motet.pilot.admission/${key}`,
	cid: `a${key}`
});

const reply = { uri: 'at://did:web:bob.test/at.motet.pilot.post/first', cid: 'first' };

const post = {
	uri: `at://${actor}/at.motet.pilot.post/answer`,
	cid: 'current',
	author: actor,
	place: { epoch: 1, seq: 4 },
	admission: admission('current'),
	value: {
		$type: 'at.motet.pilot.post',
		body: 'Get the lantern.',
		world,
		scene,
		reply,
		register: 'in-character',
		createdAt: '2026-01-02T00:00:00Z',
		roll: { count: 1, sides: 6, modifier: 0 }
	}
};

const filters = {
	revision: 'v1',
	muted: [],
	blocked: [],
	words: ['red flag'],
	content: 'warn',
	spoilers: 'warn'
};

function read(current: defs.AdmittedPost = post) {
	const content = decodePost(current);

	if (!content) throw new Error('Invalid public post');

	return render(ScenePost, {
		props: {
			post: current,
			actor,
			author: current.author,
			content,
			filters,
			safe: true,
			editable: true,
			worldDid: world,
			sceneKey: scene,
			identity: createRawSnippet<[string]>(() => ({ render: () => '<span>Player</span>' })),
			path: '/w/did:web:harbour.test/play/pier',
			target: { world: encodeURIComponent(world), scene },
			date: '2 Jan',
			marked: false,
			failed: false,
			save: vi.fn()
		}
	});
}

function hideTab() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
}

function refreshed(current: defs.AdmittedPost = post, archived = false, characters?: string[]) {
	return Response.json({
		world: { did: world, config: { archived } },
		scene: {
			uri: `at://${world}/at.motet.pilot.scene/${scene}`,
			cid: 'scene',
			value: {
				$type: 'at.motet.pilot.scene',
				openedBy: actor,
				title: 'The pier',
				state: 'open',
				cast: [actor],
				characters
			}
		},
		posts: [current]
	});
}

function changeLanes() {
	return window.dispatchEvent(new Event('motet:changing-lanes', { cancelable: true }));
}

const controls = { setCast: false, close: false, exactPublicEdits: true };

function mockAccess(scenePage = () => refreshed()) {
	vi.stubGlobal('fetch', async (url: string) => {
		if (url.includes('.getScene?')) return scenePage();

		return Response.json(url.endsWith('.moderationSafety') ? filters : controls);
	});
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// A manual reveal should not extend to an image, or to an older version of the post.
it('withholds history and images for muted or blocked posts, including caption matches', async () => {
	const author = 'did:web:bob.test';

	const screen = await read({
		...post,
		...reply,
		author,
		value: { ...post.value, reply: undefined, images: [{ alt: 'Cliff map' }] }
	});

	const history = screen.getByRole('button', { name: 'Earlier versions' });
	const gallery = screen.getByRole('button', { name: 'View image', exact: true });
	await expect.element(history).toBeVisible();
	await expect.element(gallery).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Edit post' })).not.toBeInTheDocument();

	for (const rule of [{ muted: [author] }, { blocked: [author] }, { words: ['cliff'] }]) {
		await screen.rerender({ filters: { ...filters, ...rule } });
		await expect.element(history).not.toBeInTheDocument();
		await expect.element(gallery).not.toBeInTheDocument();
	}
});

// A CID-only cursor would lose the oldest A after the prose changed to B and back.
it('walks distinct admissions at one place and clears the previous comparison on tab hide', async () => {
	const middle = {
		...post,
		cid: 'middle',
		admission: admission('middle'),
		value: { ...post.value, body: 'Get the rope.' }
	};

	const oldest = { ...post, admission: admission('oldest') };
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('.moderationSafety')) return Response.json(filters);

		if (!url.endsWith('.postHistory') || new Headers(init.headers).get('X-Motet-Account') !== actor)
			return Response.error();
		requests.push(JSON.parse(String(init.body)));

		return Response.json(
			requests.length === 1 ? { post: middle, before: middle.admission } : { post: oldest }
		);
	});
	const screen = await read();
	await screen.getByRole('button', { name: 'Earlier versions' }).click();
	const comparison = screen.getByRole('dialog', { name: 'Earlier versions' });
	await expect.element(comparison).toHaveTextContent(middle.value.body);
	await comparison.getByRole('button', { name: 'One version earlier' }).click();
	await expect.poll(() => comparison.getByText(post.value.body).elements()).toHaveLength(2);
	const base = { actor, world, scene, admission: post.admission, mode: 'earlier' };
	expect(requests).toEqual([base, { ...base, before: middle.admission }]);
	hideTab();
	await expect.element(comparison).not.toBeInTheDocument();
});

// A gap in history must not be filled by a different admission at the same place.
it('marks an edit and shows its predecessor only while the same safety settings apply', async () => {
	const previous = {
		...post,
		cid: 'earlier',
		admission: admission('earlier'),
		value: { ...post.value, body: 'Ask the pilot.' }
	};

	let prior = { ...previous, admission: admission('different') };
	let settings = filters;
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(url.endsWith('.moderationSafety') ? settings : { post: prior })
	);

	const screen = await read({
		...post,
		value: { ...post.value, previousAdmission: previous.admission }
	});

	await expect.element(screen.getByText('Edited', { exact: true })).toBeVisible();
	const earlier = screen.getByRole('button', { name: 'Earlier versions' });
	const comparison = screen.getByRole('dialog', { name: 'Earlier versions' });

	async function unavailable() {
		await earlier.click();
		await expect.element(comparison).toHaveTextContent('Version unavailable');
		expect(comparison.element().textContent).not.toContain(previous.value.body);
		await comparison.getByRole('button', { name: 'Close' }).click();
		await expect.element(comparison).not.toBeInTheDocument();
	}

	await unavailable();
	prior = previous;
	settings = { ...filters, revision: 'v2' };
	await unavailable();
	settings = filters;
	await earlier.click();
	await expect.element(comparison).toHaveTextContent(previous.value.body);
	window.dispatchEvent(new Event('motet:changing-account'));
	await expect.element(comparison).not.toBeInTheDocument();
});

// A latest-by-URI fallback could rewrite the meaning of Alice's reply. Filtering only
// raw markup would let a muted phrase split by emphasis into the comparison.
it('shows only the exact reply target and withholds filtered or substituted versions', async () => {
	const answered = {
		...post,
		...reply,
		author: 'did:web:bob.test',
		place: { epoch: 1, seq: 3 },
		admission: admission('first'),
		value: { ...post.value, reply: undefined, body: 'Where is the light?' }
	};

	const responses = [
		{ ...answered, cid: 'newer', value: { ...answered.value, body: 'Not the target' } },
		{ ...answered, value: { ...answered.value, body: 'A red *flag*' } },
		answered
	];

	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('.moderationSafety')) return Response.json(filters);
		const request = JSON.parse(String(init.body));

		if (
			request.mode !== 'reply' ||
			request.admission.uri !== post.admission.uri ||
			request.admission.cid !== post.admission.cid
		)
			return Response.error();

		return Response.json({ post: responses.shift() });
	});
	const screen = await read();
	const button = screen.getByRole('button', { name: 'Version replied to' });
	const dialog = screen.getByRole('dialog', { name: 'Version replied to' });

	for (const unavailable of ['Not the target', 'flag']) {
		await button.click();
		await expect.element(dialog).toHaveTextContent('Version unavailable');
		expect(dialog.element().textContent).not.toContain(unavailable);
		await dialog.getByRole('button', { name: 'Close' }).click();
		await expect.element(dialog).not.toBeInTheDocument();
	}

	await button.click();
	await expect.element(dialog).toHaveTextContent(answered.value.body);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(dialog).not.toBeInTheDocument();
});

// A regular assignment must not forbid borrowing. Removing that assignment
// later must not let a stale grant pass as narration when the tab returns.
it.each(['revoked', 'replaced', 'new card version'])(
	'allows an NPC edit over an assigned role but refuses to resume it after %s',
	async (change) => {
		const npc = {
			author: 'did:web:owner.test',
			name: 'Keeper',
			card: nextTid(),
			controller: actor,
			grant: nextTid(),
			cid: 'keeper'
		};

		const borrowed = { ...post, npcName: npc.name, value: { ...post.value, npc } };
		const role = `at://${actor}/at.motet.pilot.character/${nextTid()}`;
		let assigned = true;
		vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
			if (url.includes('.getScene?')) return refreshed(borrowed, false, assigned ? [role] : []);

			if (url.endsWith('.moderationSafety')) return Response.json(filters);

			if (!url.endsWith('.sceneTools')) return Response.json(controls);

			if (new Headers(init.headers).get('X-Motet-Account') !== actor) return Response.error();
			const next = change === 'replaced' ? { ...npc, grant: nextTid() } : { ...npc, cid: 'new' };

			return Response.json({
				actor,
				world,
				scene,
				sceneCid: 'scene',
				revision: nextTid(),
				canAsk: false,
				canAssign: false,
				prompts: [],
				grants: assigned ? [npc] : change === 'revoked' ? [] : [next]
			});
		});
		const screen = await read(borrowed);
		await screen.getByRole('button', { name: 'Edit post' }).click();
		const text = screen.getByRole('textbox', { name: 'Post text' });
		await text.fill('Unpublished correction');
		hideTab();
		assigned = false;
		await screen.getByRole('button', { name: 'Resume edit' }).click();
		await expect.element(screen.getByText(/no longer be edited/)).toBeVisible();
		await expect.element(text).not.toBeInTheDocument();
	}
);

// A lost receipt must not mint a second operation, copy a roll, or move an edit to a newer base.
it('rechecks the place after hiding and retries only the frozen prose change', async () => {
	await page.viewport(390, 844);
	const attempts: edits.EditPostInput[] = [];
	const checking = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('.getScene?')) return attempts.length ? checking.promise : refreshed();

		if (url.endsWith('.moderationSafety')) return Response.json(filters);

		if (new Headers(init.headers).get('X-Motet-Account') !== actor) return Response.error();

		if (url.includes('.getSceneControls?')) return Response.json(controls);

		if (!url.endsWith('.editPost')) return Response.error();
		attempts.push(JSON.parse(String(init.body)));

		if (attempts.length === 1) return Response.error();

		if (attempts.length === 2)
			return Response.json({ uri: post.uri, cid: 'edited', status: 'pending' });

		return Response.json({
			uri: post.uri,
			cid: attempts.length === 3 ? 'other' : 'edited',
			status: 'admitted',
			...post.place
		});
	});
	const screen = await read();
	const text = screen.getByRole('textbox', { name: 'Post text' });
	await screen.getByRole('button', { name: 'Edit post' }).click();
	await expect.element(text).toHaveValue(post.value.body);
	const body = 'Get the blue lantern.';
	await text.fill(body);
	await screen.getByRole('button', { name: 'Publish edit' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/confirm/);
	hideTab();
	vi.stubGlobal('confirm', () => false);
	expect(changeLanes()).toBe(false);
	await screen.getByRole('button', { name: 'Resume edit' }).click();
	await expect.element(text).not.toBeInTheDocument();
	checking.resolve(refreshed());
	await expect.element(text).toHaveValue(body);
	await expect.element(text).toHaveAttribute('readonly');
	const retry = screen.getByRole('button', { name: 'Retry edit' });
	await retry.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('not confirmed');
	await retry.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Could not confirm');
	await retry.click();
	await expect.element(screen.getByText(/Edit accepted/)).toBeVisible();

	const input = {
		actor,
		world,
		scene,
		post: { uri: post.uri, cid: post.cid },
		previousAdmission: post.admission,
		body,
		op: attempts[0].op
	};

	expect(attempts).toEqual([input, input, input, input]);
	expect(changeLanes()).toBe(true);
	await expect.element(screen.getByText(post.value.body)).toBeVisible();
});

// Temporary concealment must not destroy an unsubmitted edit. Account loss must not
// leave the draft or its unload guard behind for the next player.
it('protects unpublished edits across a hidden tab and clears them on account loss', async () => {
	vi.stubGlobal('confirm', () => false);
	mockAccess();
	const screen = await read();
	const text = screen.getByRole('textbox', { name: 'Post text' });
	await screen.getByRole('button', { name: 'Edit post' }).click();
	const body = 'Get the lamps from below deck.';
	await text.fill(body);
	await screen.getByRole('button', { name: 'Cancel' }).click();
	await expect.element(text).toHaveValue(body);
	hideTab();
	await expect.element(text).not.toBeInTheDocument();
	expect(changeLanes()).toBe(false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	const resume = screen.getByRole('button', { name: 'Resume edit' });
	await resume.click();
	await expect.element(text).toHaveValue(body);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(text).not.toBeInTheDocument();
	await expect.element(resume).not.toBeInTheDocument();
	expect(changeLanes()).toBe(true);
});

// The current post bytes can match even after an intervening edit. Do not silently rebase a draft.
it.each(['new admission', 'archive'])(
	'does not reopen a draft after %s under identical prose',
	async (change) => {
		let available = true;
		mockAccess(() => {
			if (available) return refreshed();

			return change === 'archive'
				? refreshed(post, true)
				: refreshed({ ...post, admission: admission('other') });
		});
		const screen = await read();
		await screen.getByRole('button', { name: 'Edit post' }).click();
		const text = screen.getByRole('textbox', { name: 'Post text' });
		await text.fill('Unpublished correction');
		available = false;
		hideTab();
		await screen.getByRole('button', { name: 'Resume edit' }).click();
		await expect.element(screen.getByText(/no longer be edited/)).toBeVisible();
		await expect.element(text).not.toBeInTheDocument();
	}
);
