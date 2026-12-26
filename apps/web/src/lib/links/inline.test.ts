import fc from 'fast-check';
import { expect, it } from 'vitest';
import { insertionIssue, plainText, reference, references } from './inline.js';

const player = { kind: 'profile', author: 'did:web:alice.test' } as const;
const profile = '/profile/did%3Aweb%3Aalice.test';
const world = 'did:web:harbour.test';
const page = '3mbw7n5hz2222';
const chapter = { kind: 'lore', world, page, anchor: 'section-2' } as const;

// A bracket in a display name must not end the label or redirect the reader.
it('round-trips adjacent picks with literal names, including link syntax and Unicode', () => {
	const settings: Pick<fc.Parameters, 'seed' | 'path'> = {};

	if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

	if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;

	const piece = fc.constantFrom(
		'[',
		']',
		'\\',
		' ',
		'*',
		'`',
		'_',
		'ל',
		'🌙',
		'é',
		`](${profile})`
	);

	const name = fc.array(piece, { maxLength: 18 }).map((parts) => ` «${parts.join('')}» `);

	fc.assert(
		fc.property(name, name, (left, right) => {
			const source = `${reference(left, chapter)}${reference(right, player)}`;
			expect(references(source)).toEqual([chapter, player]);
			expect(plainText(source)).toBe(left + right);
			expect(plainText(`*title*: ${source}`, false)).toBe(`*title*: ${left}${right}`);
		}),
		settings
	);
});

// An editor and reader that disagree could create an invisible page relationship.
it('rejects empty or ID-only names in both picked and hand-written references', () => {
	for (const label of [
		'',
		' \u200b ',
		'\u202eAlice',
		'A\nB',
		'A\0B',
		player.author,
		page,
		`at://${world}/x/${page}`,
		'a'.repeat(641)
	]) {
		expect(reference(label, player)).toBeNull();
		expect(references(`[${label}](${profile})`)).toEqual([]);
	}

	const name = ']'.repeat(640);
	const source = reference(name, player);
	expect(source && plainText(source)).toBe(name);
	expect(plainText(`[announcements](${profile})`)).toBe('announcements');
});

// Pasted URLs, code samples and lookalikes must never become backlinks.
it('counts only explicit reader links in order, even after invalid syntax', () => {
	const real = `[@Alice](${profile})`;

	const literal = [
		`[site](https://motet.test${profile})`,
		`[raw](/profile/${player.author})`,
		`[nested ${real}](${profile})`,
		`[nested](https://other.test/${real})`,
		`[extra](${profile}?edit)`,
		'[private](/play/continue)',
		`\\${real}`,
		`@Alice ${profile}`
	].join(' · ');

	expect(plainText(literal)).toBe(literal);
	expect(references(`${real} \`${real}\` ${literal} ${real}`)).toEqual([player, player]);
	expect(references('*a* '.repeat(512) + real)).toEqual([]);
});

// A backtick in a name can end a code span early. Counting one more active link
// would accept a literal address and unexpectedly activate the author's example.
it('accepts only the picked destination without displacing other reader links', () => {
	const old = `[Alice](${profile})`;
	const before = '`Try here: ' + old + '`';
	const picked = '[Road`](/w/did%3Aweb%3Aharbour.test/lore)';
	const after = before.replace('here', picked);
	expect(references(after)).toEqual([player]);
	expect(insertionIssue([before], [after], picked, true)).not.toBe('');

	const full = '*title* '.repeat(128);
	expect(insertionIssue([full], [full + old], old, true)).not.toBe('');
	expect(insertionIssue([full], [full, old], old, true)).toBe('');
	expect(insertionIssue([full], [full + old], old, false)).toBe('');
});

// Formatting inside identifiers or across lines would silently change ordinary prose.
it('leaves punctuation, quoted spaces and Unicode word boundaries intact', () => {
	const text = '“  4*5*6  ”  Δ_α_β  é_m_  🗺️  ___name___\n*one\ntwo*  _ padded _  **missing*';
	expect(plainText(text)).toBe(text);
});
