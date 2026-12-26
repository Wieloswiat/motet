import {
	at_motet_pilot_membercharacters as api,
	type at_motet_pilot_play_membercharacters as characters,
	type at_motet_pilot_worlddefs as defs
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { playerDid } from '#lib/components/players.js';
import { isString, nameTooLong } from '#lib/text.js';

export type MemberRole = defs.MemberRole;

export type Character = characters.Entry;

export type CharacterRequest = api.MemberCharactersInput;

export type CastChoice = Pick<Character, 'id' | 'revision' | 'author' | 'name'> & {
	cursor?: string;
};

function tid(value: string) {
	return isString(value) && /^[234567abcdefghij][234567a-z]{12}$/.test(value);
}

export function validRole(value: {
	id?: unknown;
	author?: unknown;
	name?: unknown;
}): value is MemberRole {
	const { id, author, name } = value;

	return (
		isString(id) &&
		tid(id) &&
		isString(author) &&
		playerDid(author) &&
		isString(name) &&
		!!name.trim() &&
		!nameTooLong(name) &&
		!/\p{Cc}/u.test(name)
	);
}

export async function memberCharacters(input: CharacterRequest, signal: AbortSignal) {
	const result = await procedure<CharacterRequest, characters.Result>(
		api.MemberCharactersNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	const { entries, cursor } = result;

	if (
		result.world !== input.world ||
		result.actor !== input.actor ||
		!Array.isArray(entries) ||
		entries.length > 100 ||
		!entries.every((entry) => validRole(entry) && tid(entry.revision)) ||
		new Set(entries.map(({ id }) => id)).size !== entries.length ||
		(cursor !== undefined && (!tid(cursor) || cursor <= (input.cursor ?? ''))) ||
		(input.action === 'list' &&
			entries.some(
				({ id }, index) =>
					id <= (entries[index - 1]?.id ?? input.cursor ?? '') || (!!cursor && id > cursor)
			))
	)
		throw new Error('Unconfirmed characters');

	return result;
}

// Re-read the name index, not every full sheet. IDs only increase; deleting
// earlier cards cannot move a selection past its original page boundary.
export async function changedChoices(
	world: string,
	actor: string,
	choices: CastChoice[],
	signal: AbortSignal
) {
	const stale: string[] = [];
	const deadline = AbortSignal.any([signal, AbortSignal.timeout(50_000)]);

	for (const [cursor, group] of Map.groupBy(choices, (choice) => choice.cursor)) {
		const page = await memberCharacters({ action: 'list', world, actor, cursor }, deadline);

		if (!page.owner || page.archived) throw new Error('Cannot open a scene');

		for (const choice of group) {
			const entry = page.entries.find(({ id }) => id === choice.id);

			if (
				!entry ||
				entry.revision !== choice.revision ||
				entry.author !== choice.author ||
				entry.name !== choice.name
			)
				stale.push(choice.id);
		}
	}

	return stale;
}
