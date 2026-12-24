import { defaultRecord } from '@motet/design/engine';
import { createRawSnippet } from 'svelte';
import { expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../../../../app.css';
import ScenePost from './ScenePost.svelte';

// A link inheriting page ink or the log accent can disappear on a filled name plate.
it.each([
	['open', 'ink'],
	['open', 'accent'],
	['log', 'ink'],
	['log', 'accent']
] as const)('keeps the speaker legible in %s posts with an %s plate', async (post, plate) => {
	const author = 'did:plc:alice';

	const content = {
		register: 'in-character',
		characterKey: 'marin',
		body: 'We cast off.',
		createdAt: '2026-01-02T00:00:00Z'
	};

	const screen = await render(ScenePost, {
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
