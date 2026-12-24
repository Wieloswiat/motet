import { rollRequest, type RollRequest } from '#lib/components/dice.js';
import { at_motet_pilot_character } from '@motet/lexicons';

// v1 saved by World and scene only. Never attribute ownerless prose to the next reader.
const prefix = 'motet.draft.v2:';
const maxDrafts = 16;
const tid = /^[234567abcdefghij][234567a-z]{12}$/;

export interface Destination {
	author: string;
	world: string;
	scene: string;
}

export interface Draft {
	op: string;
	body: string;
	register: string;
	character?: string;
	roll?: RollRequest;
}

export interface SavedDraft {
	draft: Draft;
	raw: string;
}

export function draftKey({ author, world, scene }: Destination): string {
	return prefix + JSON.stringify([author, world, scene]);
}

export function ownCharacter(author: string, uri: string): boolean {
	const start = `at://${author}/${at_motet_pilot_character.CharacterNsid}/`;

	return uri.startsWith(start) && tid.test(uri.slice(start.length));
}

export class UnreadableDraft extends Error {
	constructor(readonly raw: string) {
		super('Invalid saved draft.');
	}
}

// Storage is untrusted. Do not copy arbitrary fields into the post procedure.
export function readDraft(destination: Destination): SavedDraft | null {
	const raw = localStorage.getItem(draftKey(destination));

	if (raw === null) return null;

	let value: Partial<Destination & Draft> | null;

	try {
		value = JSON.parse(raw);
	} catch {
		throw new UnreadableDraft(raw);
	}

	/* oxlint-disable anti-slop/no-runtime-typeof */
	if (
		!value ||
		value.author !== destination.author ||
		value.world !== destination.world ||
		value.scene !== destination.scene ||
		typeof value.op !== 'string' ||
		!tid.test(value.op) ||
		typeof value.body !== 'string' ||
		value.body.length > 65536 ||
		!value.body.trim() ||
		(value.register !== 'in-character' && value.register !== 'out-of-character') ||
		(value.character !== undefined &&
			(value.register !== 'in-character' ||
				typeof value.character !== 'string' ||
				!ownCharacter(destination.author, value.character)))
	)
		throw new UnreadableDraft(raw);
	/* oxlint-enable anti-slop/no-runtime-typeof */

	const { op, body, register, character } = value;

	const roll = value.roll === undefined ? undefined : rollRequest(value.roll);

	if (roll === null) throw new UnreadableDraft(raw);

	return { raw, draft: { op, body, register, character, roll } };
}

export class DraftConflict extends Error {}

export class DraftLimit extends Error {}

// All tabs share one lock so two first saves cannot also race the browser-wide limit.
// A storage or lock failure must leave the old copy intact, never fall back to an unlocked write.
export function changeDraft(
	destination: Destination,
	expected: SavedDraft | UnreadableDraft | null,
	next: Draft | null,
	signal: AbortSignal
): Promise<SavedDraft | null> {
	return navigator.locks.request(prefix, { signal }, () => {
		const key = draftKey(destination);

		if (localStorage.getItem(key) !== (expected?.raw ?? null)) throw new DraftConflict();

		if (!next) {
			localStorage.removeItem(key);

			return null;
		}

		if (next.body.length > 65536 || !next.body.trim()) throw new Error('Invalid draft length.');

		if (!expected) {
			let count = 0;

			for (let i = 0; i < localStorage.length; i++) {
				if (localStorage.key(i)?.startsWith(prefix)) count++;
			}

			if (count >= maxDrafts) throw new DraftLimit();
		}

		// A later save of identical prose still belongs to the tab that made it.
		const raw = JSON.stringify({ ...destination, ...next, revision: crypto.randomUUID() });
		localStorage.setItem(key, raw);

		return { draft: next, raw };
	});
}
