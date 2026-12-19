import { afterEach, expect, it, vi } from 'vitest';
import { previewPost, type ProseNode } from './prose-preview.js';

const input = { source: 'First paragraph.' };
const signal = new AbortController().signal;

afterEach(() => {
	vi.unstubAllGlobals();
});

// Accepting a safe-looking prefix could hide dropped content or let a nested
// tag supply a URL, event handler or a different interpretation of the text.
it('rejects the entire preview for an unrecognized node or field at any depth', async () => {
	for (const node of [
		null,
		'raw HTML',
		{ text: 4 },
		{ text: 'safe', tag: 'strong', children: [] },
		{ tag: 'svg', children: [] },
		{ tag: 'img', children: [] },
		{ tag: 'a', children: [] },
		{ tag: 'script', children: [] },
		{ tag: 'p', children: [], style: 'color:red' },
		{ tag: 'em', children: [], onclick: 'action()' },
		{ tag: 'br', children: [{ text: 'lost' }] },
		{ tag: 'strong', children: null }
	]) {
		const nodes = [{ text: 'safe' }, { tag: 'blockquote', children: [node] }];
		vi.stubGlobal('fetch', async () => Response.json({ nodes }));
		await expect(previewPost(input, signal)).rejects.toThrow();
	}

	vi.stubGlobal('fetch', async () => Response.json({ nodes: [], warnings: ['omitted link'] }));
	await expect(previewPost(input, signal)).rejects.toThrow();
});

// Checking only root length or resetting a budget per sibling misses wide and deep trees.
it('counts text and elements across all branches and limits nesting independently', async () => {
	const leaves = Array.from({ length: 1023 }, () => ({ text: 'x' }));

	const nodes = [
		{ tag: 'p', children: leaves },
		{ tag: 'p', children: leaves }
	];

	vi.stubGlobal('fetch', async () => Response.json({ nodes }));
	await expect(previewPost(input, signal)).resolves.toHaveLength(2);
	leaves.push({ text: 'y' });
	await expect(previewPost(input, signal)).rejects.toThrow();
	let tree: ProseNode = { text: 'x' };

	for (let depth = 1; depth < 16; depth++) tree = { tag: 'em', children: [tree] };

	vi.stubGlobal('fetch', async () => Response.json({ nodes: [tree] }));
	await expect(previewPost(input, signal)).resolves.toHaveLength(1);
	tree = { tag: 'strong', children: [tree] };
	await expect(previewPost(input, signal)).rejects.toThrow();
});

// JavaScript character counts miss multibyte overflow. A proxy may also omit Content-Length.
it('sends no oversized draft and stops a streamed reply beyond the UTF-8 budget', async () => {
	const empty = JSON.stringify({ nodes: [{ text: '' }] });
	let text = 'é'.repeat((256 * 1024 - empty.length) / 2);
	const request = vi.fn(async () => Response.json({ nodes: [{ text }] }));
	vi.stubGlobal('fetch', request);
	const source = 'é'.repeat(32_768);
	await expect(previewPost({ source: source + 'x' }, signal)).rejects.toThrow();
	expect(request).not.toHaveBeenCalled();
	await expect(previewPost({ source }, signal)).resolves.toHaveLength(1);
	text += 'é';
	await expect(previewPost(input, signal)).rejects.toThrow();
});
