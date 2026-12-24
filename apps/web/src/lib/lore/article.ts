type Block =
	| { kind: 'heading'; text: string; id: string }
	| { kind: 'spoiler'; topic: string; text: string }
	| { kind: 'table'; headings: string[]; rows: string[][] }
	| { kind: 'paragraph'; text: string };

// Parse only complete line delimiters; none of the source is HTML. In particular,
// headings inside a spoiler must never escape into the table of contents.
export function article(source: string): Block[] {
	const lines = source.split(/\r?\n/);
	const blocks: Block[] = [];
	const paragraph: string[] = [];

	function flush() {
		if (paragraph.length) {
			blocks.push({ kind: 'paragraph', text: paragraph.join('\n') });
			paragraph.length = 0;
		}
	}

	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];

		if (!line.trim()) {
			flush();
		} else if (line.startsWith('## ') && line.slice(3).trim()) {
			flush();
			blocks.push({ kind: 'heading', text: line.slice(3).trim(), id: `section-${i + 1}` });
		} else if (line === ':::spoiler' || line.startsWith(':::spoiler ')) {
			flush();
			const begin = i + 1;

			while (++i < lines.length && lines[i].trimEnd() !== ':::') {
				// An unfinished spoiler remains closed through the end of the page.
			}

			blocks.push({
				kind: 'spoiler',
				topic: line.slice(10).trim(),
				text: lines.slice(begin, i).join('\n')
			});
		} else if (isRow(line)) {
			const begin = i;

			while (i + 1 < lines.length && isRow(lines[i + 1])) i++;

			const [headings, ...rows] = lines.slice(begin, i + 1).map((row) =>
				row
					.slice(1, -1)
					.split('|')
					.map((cell) => cell.trim())
			);

			if (
				rows.length &&
				headings.length <= 12 &&
				rows.every((row) => row.length === headings.length)
			) {
				flush();
				blocks.push({ kind: 'table', headings, rows });
			} else {
				for (let j = begin; j <= i; j++) paragraph.push(lines[j]);
			}
		} else {
			paragraph.push(line);
		}
	}

	flush();

	return blocks;
}

function isRow(line: string) {
	return line.startsWith('|') && line.endsWith('|') && line.length > 2;
}
