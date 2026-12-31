import {
	at_motet_pilot_campaign as api,
	type at_motet_pilot_campaigndefs as defs
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { byteLength, isString } from '#lib/text.js';

export type Entry = defs.Entry;

export type Content = defs.Content;

export type Change = api.CampaignInput;

export type Book = api.CampaignOutput;

export type Audience = 'members' | 'gm';

export const limit = 128;
export const pinLimit = 3;

export const sections = [
	{ label: 'Timeline', kinds: ['chapter', 'event'] },
	{ label: 'Locations', kinds: ['location'] },
	{ label: 'Relationships', kinds: ['relationship'] },
	{ label: 'Journals', kinds: ['journal'] },
	{ label: 'Sessions', kinds: ['session'] },
	{ label: 'Announcements', kinds: ['announcement'] }
];

const kinds = sections.flatMap((section) => section.kinds);

export function writable(book: Book, kind: string, author = book.actor, deleting = false) {
	if (book.archived || (book.audience === 'gm') !== (kind === 'note')) return false;

	if (kind === 'session' || kind === 'announcement') return book.scenes;

	if (kind === 'journal') return book.actor === author || (deleting && book.lore);

	return book.lore;
}

function validPin(content: Content) {
	if (content.kind !== 'announcement') return content.pinned === undefined;

	return (
		(content.pinned === true || content.pinned === false) &&
		content.links.length === 0 &&
		content.date === undefined &&
		content.startsAt === undefined &&
		content.fromName === undefined &&
		content.toName === undefined
	);
}

const tid = /^[234567ab][2-7a-z]{12}$/;

function validEntry({ id, revision, author, content, attendance }: Entry, gm: boolean) {
	return (
		isString(id) &&
		tid.test(id) &&
		isString(revision) &&
		tid.test(revision) &&
		revision >= id &&
		isString(author) &&
		(gm ? content.kind === 'note' : kinds.includes(content.kind)) &&
		isString(content.title) &&
		!!content.title.trim() &&
		byteLength(content.title) <= 240 &&
		isString(content.body) &&
		byteLength(content.body) <= 8192 &&
		Array.isArray(content.links) &&
		content.links.length <= 8 &&
		new Set(content.links).size === content.links.length &&
		content.links.every(isString) &&
		validPin(content) &&
		(content.date === undefined || isString(content.date)) &&
		(content.kind !== 'relationship' || (isString(content.fromName) && isString(content.toName))) &&
		(content.kind !== 'session' ||
			(isString(content.startsAt) && Number.isFinite(Date.parse(content.startsAt)))) &&
		Array.isArray(attendance) &&
		attendance.length <= (content.kind === 'session' ? 101 : 0) &&
		attendance.every(
			(rsvp) => isString(rsvp.member) && ['yes', 'no', 'maybe'].includes(rsvp.answer)
		)
	);
}

async function page(input: Change, signal: AbortSignal) {
	signal.throwIfAborted();

	const result = await procedure<Change, Book>(
		api.CampaignNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	const { actor, world, membersOnly, audience, archived, lore, scenes, cursor, entries } = result;

	if (
		actor !== input.actor ||
		world !== input.world ||
		membersOnly !== input.membersOnly ||
		audience !== input.audience ||
		(audience === 'gm' && !lore) ||
		![archived, lore, scenes].every((value) => value === true || value === false) ||
		!Array.isArray(entries) ||
		entries.length > 12 ||
		(archived && input.op !== undefined) ||
		(cursor !== undefined && (entries.length !== 12 || !cursor || entries.at(-1)?.id !== cursor))
	)
		throw new Error('Unconfirmed campaign access');

	if (!entries.every((entry) => validEntry(entry, audience === 'gm')))
		throw new Error('Invalid campaign entry');

	// The short list is a separate read, newest revision first. Never follow
	// a cursor into the full campaign on behalf of an overview.
	if (input.action === 'pinned') {
		if (
			audience !== 'members' ||
			cursor !== undefined ||
			entries.length > pinLimit ||
			new Set(entries.map(({ id }) => id)).size !== entries.length ||
			entries.some(
				({ content, revision }, index) =>
					!content.pinned || (index > 0 && entries[index - 1].revision <= revision)
			)
		)
			throw new Error('Invalid pinned announcements');
	} else {
		let previous = input.cursor ?? '';

		for (const entry of entries) {
			if (entry.id <= previous) throw new Error('Invalid campaign page');
			previous = entry.id;
		}
	}

	return result;
}

// The host pages by creation order, not by story date. Never publish a partial
// chronology, or mix pages fetched under different permissions.
export async function campaign(input: Change, signal: AbortSignal): Promise<Book> {
	const { actor, world, membersOnly, audience } = input;
	const book = await page(input, signal);

	while (book.cursor) {
		const next = await page(
			{ actor, world, membersOnly, audience, action: 'list', cursor: book.cursor },
			signal
		);

		if (
			book.archived !== next.archived ||
			book.lore !== next.lore ||
			book.scenes !== next.scenes ||
			book.entries.length + next.entries.length > limit
		)
			throw new Error('Campaign changed while loading');

		book.entries.push(...next.entries);
		book.cursor = next.cursor;
	}

	return book;
}
