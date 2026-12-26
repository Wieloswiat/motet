import type {
	at_motet_pilot_listcharacters as list,
	at_motet_pilot_listworldcharacters as directory
} from '@motet/lexicons';
import { plainText } from '#lib/links/inline.js';

// A link can split a muted word. Check the source and what the reader will see.
export function sheetText({ name, summary, sheet }: list.Card) {
	const facts = [
		name,
		sheet?.epithet,
		sheet?.affiliation,
		sheet?.homeland,
		sheet?.age,
		sheet?.traits
	];

	const prose = [summary, sheet?.appearance, sheet?.motive, sheet?.relationships];

	for (const field of sheet?.fields ?? []) {
		const answer = sheet?.answers?.find(({ id }) => id === field.id)?.value.join('\n');

		if (!answer) continue;
		facts.push(field.label);

		if (field.kind === 'long') prose.push(answer);
		else facts.push(answer);
	}

	for (const value of prose) {
		if (!value) continue;
		facts.push(value);
		const visible = plainText(value, false);

		if (visible !== value) facts.push(visible);
	}

	return facts.join(' ');
}

export function entryText({ card, displayName, handle, author }: directory.Entry) {
	return [sheetText(card), displayName, handle ? `@${handle}` : author].join(' ');
}
