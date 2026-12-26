import { insideSpoiler } from './article.js';

export const tools = [
	{ label: 'Heading', icon: 'title' },
	{ label: 'Bold', icon: 'format_bold' },
	{ label: 'Italic', icon: 'format_italic' },
	{ label: 'Bulleted list', icon: 'format_list_bulleted' },
	{ label: 'Numbered list', icon: 'format_list_numbered' },
	{ label: 'Quote', icon: 'format_quote' },
	{ label: 'Spoiler', icon: 'visibility_off' },
	{ label: 'Table', icon: 'table_chart' },
	{ label: 'Callout', icon: 'info' }
] as const;

export type Tool = (typeof tools)[number]['label'];

type Change =
	{ issue: string } | { from: number; to: number; text: string; start: number; end: number };

// Offsets are UTF-16 indices, as in textarea.selectionStart. Work on the textarea
// value, not the original record: the browser has normalized CRLF to LF here.
export function format(
	source: string,
	from: number,
	to: number,
	tool: Tool | 'Insert link',
	link = ''
): Change {
	// A selection ending at column zero doesn't include that next line.
	if (to > from && source[to - 1] === '\n') to--;
	const lineStart = from ? source.lastIndexOf('\n', from - 1) + 1 : 0;
	const next = source.indexOf('\n', to);
	const lineEnd = next < 0 ? source.length : next;
	const lines = source.slice(lineStart, lineEnd);

	// Prefixing the opening delimiter would make an entire spoiler visible.
	if (/^:::/m.test(lines))
		return { issue: 'Select the text inside the spoiler, not the delimiters.' };

	const inline = tool === 'Insert link' || tool === 'Bold' || tool === 'Italic';

	if (!inline && insideSpoiler(source, from, to))
		return { issue: 'Use only inline formatting inside a spoiler.' };

	if (inline && /^#{2,3} /.test(lines) && !insideSpoiler(source, from, to))
		return { issue: 'Headings use plain text.' };

	if (tool === 'Insert link') {
		if (lines.startsWith('|') && link.includes('|'))
			return { issue: 'Use a link label without | in a table.' };

		return { from, to, text: link, start: link.length, end: link.length };
	}

	if (tool === 'Bold' || tool === 'Italic') {
		const mark = tool === 'Bold' ? '*' : '_';
		const selected = source.slice(from, to);

		if (selected.includes('\n')) return { issue: 'Select words on one line.' };

		if (source[from - 1] === mark && source[to] === mark) {
			const line = source.slice(lineStart, from - 1) + selected + source.slice(to + 1, lineEnd);

			if (line.trimEnd() === ':::') return { issue: 'Keep the spoiler delimiter on its own line.' };

			return { from: from - 1, to: to + 1, text: selected, start: 0, end: selected.length };
		}

		return { from, to, text: mark + selected + mark, start: 1, end: selected.length + 1 };
	}

	// Each block must start and finish on its own line. Keep adjacent prose
	// outside a new table or spoiler, even for a selection within a sentence.
	if (tool === 'Spoiler' || tool === 'Table') {
		const selected = source.slice(from, to);

		if (tool === 'Spoiler' && selected.startsWith(':::'))
			return { issue: 'Keep delimiters outside the selection.' };

		if (tool === 'Table' && selected.includes('|'))
			return { issue: 'Select text without | for table rows.' };
		const before = from > lineStart ? '\n' : '';
		const after = to < lineEnd ? '\n' : '';
		const table = tool === 'Table';
		const prefix = before + (table ? '|Name|Value|\n|' : ':::spoiler\n');
		const content = selected || (table ? 'Item' : 'Spoiler');
		const rows = table ? content.split('\n').join('| |\n|') : content;
		const text = prefix + rows + (table ? '| |' : '\n:::') + after;

		return { from, to, text, start: prefix.length, end: prefix.length + rows.length };
	}

	const intro = tool === 'Callout' ? '> [!NOTE]\n' : '';
	const content = lines || (tool.endsWith('list') ? 'Item' : tool);

	const text =
		intro +
		content
			.split('\n')
			.map((line, i) => {
				switch (tool) {
					case 'Heading':
						return `## ${line}`;
					case 'Bulleted list':
						return `- ${line}`;
					case 'Numbered list':
						return `${i + 1}. ${line}`;
					default:
						return `> ${line}`;
				}
			})
			.join('\n');

	const start = lines ? 0 : text.length - content.length;

	return { from: lineStart, to: lineEnd, text, start, end: text.length };
}
