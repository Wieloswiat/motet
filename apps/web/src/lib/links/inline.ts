import { parseTarget, targetPath, type LinkTarget } from './targets.js';

type Part =
	| { kind: 'text' | 'strong' | 'em' | 'code'; text: string }
	| { kind: 'link'; text: string; href: string; target: LinkTarget };

const maxLabel = 640;

function readable(label: string) {
	if (label.length > maxLabel || /[\p{Cc}\p{Cs}\p{Bidi_Control}\p{Zl}\p{Zp}]/u.test(label))
		return false;
	const visible = label.replace(/\p{Default_Ignorable_Code_Point}/gu, '').trim();

	return (
		/[^\s\p{M}]/u.test(visible) &&
		!/^(?:did:|at:\/\/)\S+$/i.test(visible) &&
		!/^bafyrei[a-z2-7]{52}$/.test(visible) &&
		// A thirteen-letter word such as 'announcements' also fits the TID alphabet.
		!/^(?=.*[2-7])[234567ab][a-z2-7]{12}$/.test(visible)
	);
}

function markup(label: string, href: string) {
	return `[${label.replace(/[\\[\]]/g, '\\$&')}](${href})`;
}

/** Escape delimiters without changing the displayed name. Never substitute an ID. */
export function reference(label: string, target: LinkTarget): string | null {
	const path = targetPath(target);

	return path && readable(label) ? markup(label, path) : null;
}

function link(label: string, path: string): Part | null {
	if (label.length > 2 * maxLabel) return null;
	const text = label.replace(/\\([\\[\]])/g, '$1');

	if (!readable(text)) return null;
	const target = parseTarget(path);

	if (!target) return null;
	const href = targetPath(target);

	// Pasting into the picker is more permissive than activating saved prose.
	return href === path ? { kind: 'link', text, href, target } : null;
}

// A failed match must stop at the next possible opener, not scan to the end
// from every '[' or '*'. Sticky patterns consume only the current candidate.
export function inline(text: string, rich: boolean, links = true): Part[] {
	const parts: Part[] = [];
	const marks = /\\.|[\r\n[\]]|`+|\*+|_+/gu;
	const candidate = /\[((?:[^\\[\]\r\n]|\\[\\[\]])*)\]\(([^)\r\n]*)(\))?/y;
	const code = /`([^`\r\n]+)`(?!`)/y;

	const emphasis =
		/(?<![\p{L}\p{N}\p{M}_*])(\*\*?|_)(?!\s)([^_*`[\]\r\n]+)(?<!\s)\1(?![\p{L}\p{N}\p{M}_*])/uy;

	// Bound the DOM even for a whole post of three-character spans. Keep the rest verbatim.
	let remaining = 128;
	let start = 0;
	let depth = 0;
	let mark;

	while (remaining && (mark = marks.exec(text))) {
		const [delimiter] = mark;
		let part: Part;

		if (delimiter === '\n' || delimiter === '\r') {
			depth = 0;
			continue;
		}

		// Nested labels are literal, not a way to activate a second destination.
		if (depth) {
			if (delimiter === '[') depth++;
			else if (delimiter === ']') depth--;
			continue;
		}

		if (delimiter === '[') {
			candidate.lastIndex = mark.index;
			const match = candidate.exec(text);

			if (!match) {
				depth++;
				continue;
			}

			marks.lastIndex = candidate.lastIndex;

			// Don't reparse an unfinished or nested URL as more markup.
			if (!match[3] || !links) continue;
			const parsed = link(match[1], match[2]);

			if (!parsed) continue;
			part = parsed;
		} else if (delimiter === '`') {
			code.lastIndex = mark.index;
			const match = code.exec(text);

			if (!match) continue;
			marks.lastIndex = code.lastIndex;

			if (!rich) continue;
			part = { kind: 'code', text: match[1] };
		} else if (rich && (delimiter === '*' || delimiter === '**' || delimiter === '_')) {
			emphasis.lastIndex = mark.index;
			const match = emphasis.exec(text);

			if (!match) continue;
			marks.lastIndex = emphasis.lastIndex;
			part = { kind: delimiter === '_' ? 'em' : 'strong', text: match[2] };
		} else continue;

		if (start < mark.index) parts.push({ kind: 'text', text: text.slice(start, mark.index) });
		parts.push(part);
		start = marks.lastIndex;
		remaining--;
	}

	if (start < text.length) parts.push({ kind: 'text', text: text.slice(start) });

	return parts;
}

function activeLinks(blocks: string[], rich: boolean) {
	const links: string[] = [];

	for (const block of blocks) {
		for (const part of inline(block, rich)) {
			if (part.kind === 'link') links.push(markup(part.text, part.href));
		}
	}

	return links;
}

/** Use the reader's block boundaries: each block has its own formatting limit. */
export function insertionIssue(
	before: string[],
	after: string[],
	picked: string,
	rich: boolean
): string {
	const previous = activeLinks(before, rich);
	const next = activeLinks(after, rich);
	// Counting links alone can mistake a newly exposed link inside code for the pick.
	const added = next.findIndex((link, index) => link !== previous[index]);

	if (
		next.length === previous.length + 1 &&
		next[added] === picked &&
		previous.every((link, index) => index < added || link === next[index + 1])
	)
		return '';

	return 'Place the cursor outside brackets, code and other links.';
}

/** Extract visible prose for moderation and excerpts without creating nested links. */
export function plainText(text: string, rich = true, links = true): string {
	return inline(text, rich, links)
		.map((part) => part.text)
		.join('');
}

/** Collect the links the reader sees in one rich block, in reading order. */
export function references(text: string): LinkTarget[] {
	const targets: LinkTarget[] = [];

	for (const part of inline(text, true)) {
		if (part.kind === 'link') targets.push(part.target);
	}

	return targets;
}
