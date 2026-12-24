import {
	at_motet_pilot_character as character,
	type at_motet_pilot_listcharacters as list
} from '@motet/lexicons';
import { byteLength, isString, nameTooLong } from '#lib/text.js';

export { byteLength };

export function cardMatches(card: list.Card, author: string, key: string): boolean {
	return (
		!!card.cid &&
		card.rkey === key &&
		card.uri === `at://${author}/${character.CharacterNsid}/${key}`
	);
}

export type Sheet = character.Sheet;

export const fields = [
	{ key: 'epithet', label: 'Epithet', limit: 320 },
	{ key: 'affiliation', label: 'Affiliation', limit: 320 },
	{ key: 'homeland', label: 'From', limit: 320 },
	{ key: 'age', label: 'Age', limit: 64 },
	{ key: 'traits', label: 'Traits', limit: 640 },
	{ key: 'appearance', label: 'Appearance', limit: 4096 },
	{ key: 'motive', label: 'Motivation', limit: 4096 },
	{ key: 'relationships', label: 'Relationships', limit: 4096 }
] as const;

export function validDraftSheet(sheet: Sheet): boolean {
	// Do not restore or send anything that the form cannot show to the author.
	/* oxlint-disable anti-slop/no-runtime-typeof */
	return (
		typeof sheet === 'object' &&
		sheet !== null &&
		!Array.isArray(sheet) &&
		Object.entries(sheet).every(
			([key, value]) => isString(value) && fields.some((field) => field.key === key)
		)
	);
	/* oxlint-enable anti-slop/no-runtime-typeof */
}

export function publicSheet(sheet: Sheet): Sheet {
	const result: Sheet = {};

	for (const { key } of fields) {
		const value = sheet[key];

		if (value) result[key] = value;
	}

	return result;
}

export function changed(sheet: Sheet, previous?: Sheet): boolean {
	return fields.some(({ key }) => (sheet[key] ?? '') !== (previous?.[key] ?? ''));
}

export function checkText(name: string, summary: string, sheet: Sheet): string {
	if (!name || nameTooLong(name)) {
		return 'Enter a name of up to 64 characters (640 bytes).';
	}

	for (const { key, label, limit } of fields) {
		if (byteLength(sheet[key] ?? '') > limit)
			return `Shorten “${label}” to ${limit} bytes or fewer.`;
	}

	return byteLength(summary) > 8192 ? 'Shorten the summary to 8,192 bytes or fewer.' : '';
}
