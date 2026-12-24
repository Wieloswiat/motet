import {
	at_motet_pilot_character as character,
	type at_motet_pilot_listcharacters as list
} from '@motet/lexicons';
import { byteLength, nameTooLong } from '#lib/text.js';

export { byteLength };

export function cardMatches(card: list.Card, author: string, key: string): boolean {
	return (
		!!card.cid &&
		card.rkey === key &&
		card.uri === `at://${author}/${character.CharacterNsid}/${key}`
	);
}

export function checkText(name: string, summary: string): string {
	if (!name || nameTooLong(name)) {
		return 'Enter a name of up to 64 characters (640 bytes).';
	}

	return byteLength(summary) > 8192 ? 'Shorten the summary to 8,192 bytes or fewer.' : '';
}
