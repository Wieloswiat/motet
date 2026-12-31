import { defaultRecord } from '@motet/design/engine';
import { createRawSnippet } from 'svelte';
import { expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../../../../app.css';
import { decodePost } from '../records.js';
import ScenePost from './ScenePost.svelte';

function readPost(body: string, register: string) {
	const author = 'did:plc:alice';

	const content = {
		register,
		characterKey: register === 'in-character' ? 'marin' : undefined,
		body,
		createdAt: '2026-01-02T00:00:00Z'
	};

	return render(ScenePost, {
		props: {
			post: {
				admission: { uri: 'at://did:plc:world/at.motet.pilot.admission/1', cid: 'a1' },
				uri: `at://${author}/at.motet.pilot.post/1`,
				cid: 'p1',
				author,
				characterName: 'Marin',
				authorName: 'Alice',
				place: { epoch: 0, seq: 1 },
				value: content
			},
			content,
			author,
			identity: createRawSnippet<[string]>(() => ({ render: () => '<span>@alice.test</span>' })),
			path: '/w/did:plc:world/play/harbour',
			target: { world: 'did:plc:world', scene: 'harbour' },
			date: '2 Jan',
			marked: false,
			failed: false,
			save: vi.fn()
		}
	});
}

// A raw grant or prompt is not a byline or a requested roll. A blocked card
// owner must not reappear in the record dialog or replace the writing player.
it('shows the admitted NPC and request only after the byline passes safety', async () => {
	const author = 'did:plc:alice';
	const owner = 'did:web:owner.test';
	const name = 'Lighthouse keeper';
	const screen = await readPost('Come in.', 'in-character');

	const raw = {
		admission: { uri: 'at://did:plc:world/at.motet.pilot.admission/1', cid: 'a1' },
		uri: `at://${author}/at.motet.pilot.post/1`,
		cid: 'p1',
		author,
		authorName: 'Alice',
		place: { epoch: 0, seq: 1 },
		value: {
			$type: 'at.motet.pilot.post',
			body: 'Come in.',
			register: 'in-character',
			createdAt: '2026-01-02T00:00:00Z',
			npc: { author: owner, controller: author, name },
			npcName: name,
			rollPrompt: '3lkpm73o53k42',
			answeredRoll: true
		},
		roll: { count: 1, sides: 6, modifier: 0, faces: [4], total: 4 }
	};

	const confirmed = { ...raw, npcName: name, answeredRoll: true };

	const show = async (post: typeof raw, blocked: string[]) => {
		const content = decodePost(post);

		if (!content) throw new Error('Expected readable post');
		await screen.rerender({
			post,
			content,
			actor: author,
			safe: true,
			filters: { blocked, revision: 'v1', words: [], muted: [], content: 'show', spoilers: 'warn' }
		});
	};

	await show(raw, []);
	await expect.element(screen.getByText(name)).not.toBeInTheDocument();
	await expect.element(screen.getByText('Requested roll')).not.toBeInTheDocument();
	await show(confirmed, []);
	await expect.element(screen.getByText(name)).toBeVisible();
	await expect.element(screen.getByText('NPC')).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'Alice' }))
		.toHaveAttribute('href', '/profile/did%3Aplc%3Aalice');
	await expect.element(screen.getByRole('figure', { name: 'Requested roll' })).toBeVisible();
	await show(confirmed, [owner]);
	await expect.element(screen.getByText(name)).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Post actions' }).click();
	await expect.element(screen.getByRole('button', { name: 'View record' })).not.toBeInTheDocument();
});

// A link inheriting page ink or the log accent can disappear on a filled name plate.
it.each([
	['open', 'ink'],
	['open', 'accent'],
	['log', 'ink'],
	['log', 'accent']
] as const)('keeps the speaker legible in %s posts with an %s plate', async (post, plate) => {
	const screen = await readPost('We cast off.', 'in-character');
	const speaker = screen.getByRole('link', { name: 'Marin' });
	const byline = screen.getByRole('link', { name: 'Alice' });
	screen.container.classList.add('m-world__root');

	for (const mode of ['light', 'dark'] as const) {
		const { palette } = window.Motet.applyWorld(
			screen.container,
			{ ...defaultRecord, composition: { names: 'plate', plate, post } },
			{ mode }
		);

		await expect.element(speaker).toHaveStyle({
			color: palette.hex[plate === 'ink' ? 'surface' : 'on-accent'],
			backgroundColor: palette.hex[plate]
		});
		await expect.element(byline).toHaveStyle({ color: palette.hex['ink-muted'] });
	}
});

// A name in prose must not replace the speaking player or change the source readers can copy.
it.each(['in-character', 'out-of-character'])(
	'keeps %s attribution separate from formatted prose',
	async (register) => {
		const body = '*Ask* [the pilot](/profile/did%3Aweb%3Abob.test).\n\n_Wait._ <em>Now!</em>';
		const screen = await readPost(body, register);
		const post = screen.getByRole('article');
		await expect
			.element(post.getByRole('link', { name: 'the pilot' }))
			.toHaveAttribute('href', '/profile/did%3Aweb%3Abob.test');
		await expect
			.element(post.getByRole('link', { name: 'Alice' }))
			.toHaveAttribute('href', '/profile/did%3Aplc%3Aalice');
		expect(post.getByRole('link', { name: 'Marin' }).elements()).toHaveLength(
			register === 'in-character' ? 1 : 0
		);
		expect(post.element().querySelector('strong')?.textContent).toBe('Ask');
		expect(post.element().querySelector('em')?.textContent).toBe('Wait.');
		await expect.element(post).toHaveTextContent('Wait. <em>Now!</em>');
		await post.getByRole('button', { name: 'Post actions' }).click();
		await post.getByRole('button', { name: 'View source' }).click();
		const source = screen.getByRole('dialog', { name: 'Post source' });
		await expect.element(source).toBeVisible();
		expect(source.element().querySelector('pre')?.textContent).toBe(body);
	}
);
