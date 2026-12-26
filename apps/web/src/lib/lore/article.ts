type Block =
	| { kind: 'heading'; text: string; id: string; level: 2 | 3 }
	| { kind: 'spoiler'; topic: string; text: string }
	| { kind: 'table'; headings: string[]; rows: string[][] }
	| { kind: 'list'; ordered: boolean; items: Item[] }
	| { kind: 'quote'; text: string; label?: 'Note' | 'Tip' }
	| { kind: 'rule' }
	| { kind: 'oversize' }
	| { kind: 'paragraph'; text: string };

type Item = { text: string; number?: number };

// Even a 16 KiB page can contain thousands of empty cells. Keep over-budget
// tables as source instead of truncating the author's rows.
const maxLength = 16384;
const maxCells = 1024;
const maxColumns = 12;
const lineBreak = /\r\n?|\n/;

function table(lines: string[], begin: number, end: number, remaining: number) {
	if (begin === end) return;
	const headings = cells(lines[begin]);

	if (headings.length > maxColumns || (end - begin + 1) * headings.length > remaining) return;
	const rows: string[][] = [];

	for (let i = begin + 1; i <= end; i++) {
		const row = cells(lines[i]);

		if (row.length !== headings.length) return;
		rows.push(row);
	}

	return { headings, rows };
}

function cells(line: string) {
	return line
		.slice(1, -1)
		.split('|', maxColumns + 1)
		.map((cell) => cell.trim());
}

function isRow(line: string) {
	return line.startsWith('|') && line.endsWith('|') && line.length > 2;
}

function item(line: string): Item | undefined {
	if (line.startsWith('- ') && line.slice(2).trim()) return { text: line.slice(2) };
	const match = /^([1-9]\d{0,2})\. /.exec(line);

	if (!match) return;
	const text = line.slice(match[0].length);

	if (text.trim()) return { text, number: Number(match[1]) };
}

function callout(line: string) {
	if (line === '> [!NOTE]') return 'Note';

	if (line === '> [!TIP]') return 'Tip';
}

function opensSpoiler(line: string) {
	return line === ':::spoiler' || line.startsWith(':::spoiler ');
}

function spoilerEnd(lines: string[], opening: number) {
	let i = opening + 1;

	while (i < lines.length && lines[i].trimEnd() !== ':::') i++;

	return i;
}

/** A nested closing fence would reveal the rest of the original spoiler. */
export function insideSpoiler(source: string, start: number, end = start): boolean {
	if (source.length > maxLength) return true;
	const lines = source.split(lineBreak);
	// A selection ending at column zero excludes that line, even after CRLF.
	const first = source.slice(0, start).split(lineBreak).length - 1;
	const through = source.slice(0, end).split(lineBreak);
	const last = Math.max(first, through.length - (through.at(-1) ? 1 : 2));

	for (let i = 0; i <= last; i++) {
		if (opensSpoiler(lines[i])) {
			i = spoilerEnd(lines, i);

			if (i >= first) return true;
		}
	}

	return false;
}

// Heading anchors count source lines, not blocks. Never parse a spoiler's
// contents into the table of contents or the page's public relationships.
export function article(source: string): readonly Block[] {
	if (source.length > maxLength) return [{ kind: 'oversize' }];
	const lines = source.split(lineBreak);
	const blocks: Block[] = [];
	const paragraph: string[] = [];
	let remaining = maxCells;

	function flush() {
		if (paragraph.length) {
			blocks.push({ kind: 'paragraph', text: paragraph.join('\n') });
			paragraph.length = 0;
		}
	}

	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];
		const heading = /^(###?) (.*)$/s.exec(line);
		const title = heading?.[2].trim();
		const first = item(line);

		if (!line.trim()) {
			flush();
		} else if (heading && title) {
			flush();
			blocks.push({
				kind: 'heading',
				text: title,
				id: `section-${i + 1}`,
				level: heading[1] === '##' ? 2 : 3
			});
		} else if (opensSpoiler(line)) {
			flush();
			const begin = i + 1;

			i = spoilerEnd(lines, i);

			blocks.push({
				kind: 'spoiler',
				topic: line.slice(10).trim(),
				text: lines.slice(begin, i).join('\n')
			});
		} else if (isRow(line)) {
			const begin = i;

			while (i + 1 < lines.length && isRow(lines[i + 1])) i++;
			const parsed = table(lines, begin, i, remaining);

			if (parsed) {
				flush();
				remaining -= (i - begin + 1) * parsed.headings.length;
				blocks.push({ kind: 'table', ...parsed });
			} else {
				for (let j = begin; j <= i; j++) paragraph.push(lines[j]);
			}
		} else if (first) {
			flush();
			const ordered = first.number !== undefined;
			const items = [first];

			while (i + 1 < lines.length) {
				const next = item(lines[i + 1]);

				if (!next || (next.number !== undefined) !== ordered) break;
				items.push(next);
				i++;
			}

			blocks.push({ kind: 'list', ordered, items });
		} else if (line.startsWith('> ') && line.slice(2).trim()) {
			flush();
			const quote = [line.slice(2)];

			while (lines[i + 1]?.startsWith('> ') && !callout(lines[i + 1])) {
				quote.push(lines[++i].slice(2));
			}

			const label = quote.length > 1 ? callout(line) : undefined;

			if (label) quote.shift();
			blocks.push({ kind: 'quote', label, text: quote.join('\n') });
		} else if (line === '---') {
			flush();
			blocks.push({ kind: 'rule' });
		} else {
			paragraph.push(line);
		}
	}

	flush();

	return blocks;
}

/** Each chunk is one visible inline formatting context, in reading order. */
export function visibleText(source: string): string[] {
	const chunks: string[] = [];

	for (const block of article(source)) {
		if (block.kind === 'paragraph' || block.kind === 'quote') chunks.push(block.text);
		else if (block.kind === 'list') {
			for (const entry of block.items) chunks.push(entry.text);
		} else if (block.kind === 'table') {
			chunks.push(...block.headings);

			for (const row of block.rows) chunks.push(...row);
		}
	}

	return chunks;
}
