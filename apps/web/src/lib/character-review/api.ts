import {
	at_motet_pilot_characterreview as api,
	at_motet_pilot_getpubliccharacter as publicCard,
	type at_motet_pilot_play_characterreview as host
} from '@motet/lexicons';
import { procedure, query } from '#lib/api.js';
import { playerDid } from '#lib/components/players.js';
import { memberCharacters } from '#lib/member-play/characters.js';
import { isString } from '#lib/text.js';
import { cardMatches, validDraftSheet } from '../../routes/characters/card.js';

export type ReviewRequest = api.CharacterReviewInput;

export type Result = host.Result;

export type Entry = host.Entry;

export type Pin = Pick<Entry, 'author' | 'id' | 'cid' | 'revision'>;

export const labels = new Map([
	['pending', 'Awaiting approval'],
	['approved', 'Approved'],
	['declined', 'Declined'],
	['retired', 'Retired']
]);

function tid(value?: string) {
	return isString(value) && /^[234567abcdefghij][234567a-z]{12}$/.test(value);
}

export function sameVersion(a: Pin, b: Pin) {
	return a.author === b.author && a.id === b.id && a.revision === b.revision && a.cid === b.cid;
}

function valid(entry: Entry, result: Result) {
	return (
		isString(entry.author) &&
		playerDid(entry.author) &&
		entry.author !== result.world &&
		(result.reviewer || entry.author === result.actor) &&
		tid(entry.id) &&
		labels.has(entry.status) &&
		(result.membersOnly
			? tid(entry.revision) && entry.cid === undefined
			: isString(entry.cid) && !!entry.cid && entry.revision === undefined)
	);
}

export async function review(input: ReviewRequest, signal: AbortSignal) {
	const result = await procedure<ReviewRequest, Result>(
		api.CharacterReviewNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	const { entries, owner, reviewer, archived, enabled } = result;

	if (
		result.world !== input.world ||
		result.actor !== input.actor ||
		result.membersOnly !== input.membersOnly ||
		!tid(result.version) ||
		![owner, reviewer, archived, enabled].every((v) => v === true || v === false) ||
		(owner && !reviewer) ||
		!Array.isArray(entries) ||
		entries.length > (enabled ? 100 : 0) ||
		!entries.every((entry) => valid(entry, result)) ||
		new Set(entries.map(({ author, id }) => `${author}/${id}`)).size !== entries.length
	)
		throw new Error('Unconfirmed character approval');

	return result;
}

// A review is not a copy of the sheet. Never substitute the latest revision
// for the one the player submitted, even when it has the same name.
export async function inspect(result: Result, entry: Entry, signal: AbortSignal) {
	const { world, actor, membersOnly } = result;
	const { author, id } = entry;

	if (membersOnly) {
		const page = await memberCharacters({ action: 'get', actor, world, id }, signal);
		const [card] = page.entries;

		if (
			page.entries.length === 1 &&
			sameVersion(entry, card) &&
			(!card.sheet || validDraftSheet(card.sheet))
		)
			return { privateCard: card };
	} else {
		// Only identifiers already in the public directory. Never send the World or review status.
		const card = await query<publicCard.GetPublicCharacterOutput>(
			(url, init) => fetch(url, { ...init, signal, referrerPolicy: 'no-referrer' }),
			publicCard.GetPublicCharacterNsid,
			{ author, rkey: id }
		);

		if (cardMatches(card, author, id) && card.cid === entry.cid) return { publicCard: card };
	}
}

export type Preview = { entry: Entry; sheet: Awaited<ReturnType<typeof inspect>> };
