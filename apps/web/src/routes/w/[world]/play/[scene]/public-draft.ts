import { isString } from '#lib/text.js';
import { rollRequest, type RollRequest } from '#lib/components/dice.js';
import { at_motet_pilot_character, at_motet_pilot_post } from '@motet/lexicons';
import { recordObject } from '#lib/moderation/reading.js';
import { storedWorldDid } from '#lib/motet/world-name.js';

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
	reply?: Reply;
}

export type Reply = { uri: string; cid: string };

// Only the AppView can confirm this version was admitted here. Never use a draft as a URL.
export function validReply(value: unknown): value is Reply {
	if (
		!recordObject(value) ||
		!('uri' in value) ||
		!('cid' in value) ||
		Object.keys(value).length !== 2
	)
		return false;
	const { uri, cid } = value;

	if (!isString(uri) || !isString(cid) || uri.length > 4096 || !/^[a-zA-Z0-9_-]{1,256}$/.test(cid))
		return false;
	const [scheme, empty, author, collection, key, extra] = uri.split('/');

	if (
		scheme !== 'at:' ||
		empty !== '' ||
		!storedWorldDid(author) ||
		collection !== at_motet_pilot_post.PostNsid ||
		!key ||
		key === '.' ||
		key === '..' ||
		!/^[a-zA-Z0-9._~:-]{1,512}$/.test(key) ||
		extra !== undefined
	)
		return false;

	return true;
}

export interface SavedDraft {
	draft: Draft;
	raw: string;
}

export function draftKey({ author, world, scene }: Destination): string {
	return prefix + JSON.stringify([author, world, scene]);
}

// Never read another player's prose while looking up an account's drafts.
export function* draftDestinations(author: string): Generator<Destination> {
	const account = `${prefix}[${JSON.stringify(author)},`;

	for (let index = 0; index < localStorage.length; index++) {
		const key = localStorage.key(index);

		if (!key?.startsWith(account)) continue;

		let parts: unknown;

		try {
			parts = JSON.parse(key.slice(prefix.length));
		} catch {
			continue;
		}

		if (!Array.isArray(parts) || !isString(parts[1]) || !isString(parts[2])) continue;
		const destination = { author, world: parts[1], scene: parts[2] };

		if (draftKey(destination) === key) yield destination;
	}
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

function transient(draft: Partial<Draft>): boolean {
	return 'images' in draft || 'mentions' in draft || 'npc' in draft || 'rollPrompt' in draft;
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
		transient(value) ||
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

	const reply = value.reply;

	if (reply !== undefined && !validReply(reply)) throw new UnreadableDraft(raw);

	return { raw, draft: { op, body, register, character, roll, reply } };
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

		// Stripping these fields but keeping the operation ID would change its retry.
		if (transient(next)) throw new Error('Not a text draft.');

		if (next.body.length > 65536 || !next.body.trim()) throw new Error('Invalid draft length.');

		if (!expected) {
			let count = 0;

			for (let i = 0; i < localStorage.length; i++) {
				if (localStorage.key(i)?.startsWith(prefix)) count++;
			}

			if (count >= maxDrafts) throw new DraftLimit();
		}

		// A later save of identical prose still belongs to the tab that made it.
		const { author, world, scene } = destination;
		const raw = JSON.stringify({ author, world, scene, ...next, revision: crypto.randomUUID() });
		localStorage.setItem(key, raw);

		return { draft: next, raw };
	});
}
