import { at_motet_pilot_previewpost as preview } from '@motet/lexicons';
import { accountHeaders } from '#lib/api.js';

const tags = [
	'p',
	'strong',
	'em',
	'code',
	'pre',
	'blockquote',
	'ul',
	'ol',
	'li',
	'br',
	'h2',
	'h3'
] as const;

const maxBytes = 256 * 1024;
const maxSourceBytes = 65_536;

export type ProseNode = { text: string } | { tag: (typeof tags)[number]; children: ProseNode[] };

// Validate the whole response before Svelte sees even the first element name.
function validTree(nodes: unknown[]): nodes is ProseNode[] {
	let remaining = 2048;

	function validNode(node: unknown, depth: number): node is ProseNode {
		/* oxlint-disable anti-slop/no-runtime-typeof */
		if (depth > 16 || remaining === 0 || !node || typeof node !== 'object' || Array.isArray(node))
			return false;
		remaining -= 1;
		const size = Object.keys(node).length;

		if ('text' in node) return size === 1 && typeof node.text === 'string';
		/* oxlint-enable anti-slop/no-runtime-typeof */

		if (size !== 2 || !('tag' in node) || !('children' in node)) return false;
		const { tag, children } = node;

		return (
			tags.some((allowed) => tag === allowed) &&
			Array.isArray(children) &&
			(tag !== 'br' || children.length === 0) &&
			children.every((child) => validNode(child, depth + 1))
		);
	}

	return nodes.every((node) => validNode(node, 1));
}

// Response.json() would buffer an unbounded body, including a compressed or chunked one.
async function readPreview(response: Response): Promise<ProseNode[]> {
	if (!response.ok || !response.body) throw new Error('Preview unavailable');
	const reader = response.body.getReader();
	const decoder = new TextDecoder('utf-8', { fatal: true });
	let bytes = 0;
	let text = '';

	try {
		for (;;) {
			const chunk = await reader.read();

			if (chunk.done) break;
			bytes += chunk.value.byteLength;

			if (bytes > maxBytes) throw new Error('Preview too large');
			text += decoder.decode(chunk.value, { stream: true });
		}
	} finally {
		await reader.cancel();
	}

	const result: preview.PreviewPostOutput = JSON.parse(text + decoder.decode());

	if (
		!result ||
		Object.keys(result).length !== 1 ||
		!Array.isArray(result.nodes) ||
		!validTree(result.nodes)
	)
		throw new Error('Invalid preview');

	return result.nodes;
}

export async function previewPost(
	{ source, createdAt }: preview.PreviewPostInput,
	signal: AbortSignal
): Promise<ProseNode[]> {
	if (source.length > maxSourceBytes || new TextEncoder().encode(source).length > maxSourceBytes)
		throw new Error('Post too large');

	const response = await fetch(`/xrpc/${preview.PreviewPostNsid}`, {
		method: 'POST',
		mode: 'same-origin',
		redirect: 'error',
		cache: 'no-store',
		headers: {
			...accountHeaders(),
			'content-type': 'application/json',
			accept: 'application/json'
		},
		body: JSON.stringify({ source, createdAt }),
		signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)])
	});

	return readPreview(response);
}
