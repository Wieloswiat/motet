import fc from 'fast-check';
import { expect, it } from 'vitest';
import { article, insideSpoiler, visibleText } from './article.js';

// Counting blocks instead of lines would silently redirect old section links.
it('keeps duplicate headings independently addressable across multiline blocks', () => {
	const line = fc.constantFrom('', '- East', '2. North', '> Text', '> [!NOTE]', '|gate|', '---');
	const settings: Pick<fc.Parameters, 'seed' | 'path'> = {};

	if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

	if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;

	fc.assert(
		fc.property(fc.array(line), fc.constantFrom('\n', '\r\n', '\r'), (lines, separator) => {
			const source = [
				'## Map',
				...lines,
				':::spoiler',
				'### Secret',
				':::  ',
				'### Map',
				'## Map'
			].join(separator);

			const headings = article(source).filter((block) => block.kind === 'heading');
			expect(headings.map((heading) => heading.id)).toEqual([
				'section-1',
				`section-${lines.length + 5}`,
				`section-${lines.length + 6}`
			]);
		}),
		settings
	);
});

// Rescanning the full draft could add a hidden page as a public backlink.
it('extracts references only from separate visible inline contexts', () => {
	const source = `## Plain title
- Route
2. Next
> [!TIP]
> Bring a torch
|Opening|Closing|
|Dawn|Noon|
:::spoiler First
### Hidden
- Treasure
:::
Outside
:::spoiler Second
> Also hidden`;

	expect(visibleText(source)).toEqual([
		'Route',
		'Next',
		'Bring a torch',
		'Opening',
		'Closing',
		'Dawn',
		'Noon',
		'Outside'
	]);
});

// A page from another client may use CR alone. Leaking the link here also creates a backlink.
it('keeps CR-only spoilers out of public links and protects their selection boundaries', () => {
	const before = 'North\r';
	const hidden = ':::spoiler\r[Map](/w/did%3Aweb%3Atrail.test/lore?page=3mbw7n5hz2222)\r:::\r';
	const source = before + hidden + 'South';
	expect(visibleText(source)).toEqual(['North', 'South']);
	expect(insideSpoiler(source, 0, before.length)).toBe(false);
	expect(insideSpoiler(source, source.indexOf('Map'))).toBe(true);
	expect(insideSpoiler(source, before.length + hidden.length)).toBe(false);
});

// Wrapping a selection that crosses an existing fence would close its spoiler too early.
it('guards the full selection and both fence lines, including an unfinished last line', () => {
	const before = '🔥\r\n';
	const first = ':::spoiler Topic\r\nSecret\r\n::: \r\n';
	const after = 'Open\r\n:::spoiler\r\n';
	const source = before + first + after;
	const open = before.length + first.length;
	expect(insideSpoiler(source, 0, before.length)).toBe(false);
	expect(insideSpoiler(source, 0, open + 1)).toBe(true);
	expect(insideSpoiler(source, before.length)).toBe(true);
	expect(insideSpoiler(source, open - 3)).toBe(true);
	expect(insideSpoiler(source, open)).toBe(false);
	expect(insideSpoiler(source, source.length)).toBe(true);
});

// Truncating a split at the column limit could discard data or make a ragged table look valid.
it('retains the entire source of malformed and over-budget tables', () => {
	const full = `|${'a|'.repeat(12)}`;
	const dense = `|${'|'.repeat(8)}`;

	for (const rows of [
		`${full}\n${full}last|`,
		`${full}more|\n${full}last|`,
		`${dense}\n`.repeat(128) + '|last||||||||'
	]) {
		expect(visibleText(rows)).toEqual([rows]);
	}

	expect(visibleText(`${full}\n${full}`)).toHaveLength(24);
});
