import {
	at_motet_pilot_memberlore as api,
	type at_motet_pilot_play_memberlore as lore,
	type at_motet_pilot_loredefs as defs
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { byteLength, isString } from '#lib/text.js';

export type Content = defs.Content;

export type Change = api.MemberLoreInput;

export type Library = lore.Result;

export type Entry = lore.Entry;

export const pageLimit = 128;

// Keep the input independent of both the response and the live editor.
export function content({ title, body, parent, links, info }: Content): Content {
	return {
		title,
		body,
		parent,
		links: [...links],
		info: info.map(({ label, value }) => ({ label, value }))
	};
}

function summary(page: lore.Summary) {
	return (
		isString(page.page) &&
		!!page.page &&
		isString(page.revision) &&
		!!page.revision &&
		isString(page.title) &&
		!!page.title.trim() &&
		byteLength(page.title) <= 360 &&
		Array.isArray(page.links) &&
		page.links.length <= 16 &&
		page.links.every(isString)
	);
}

function validEntry(entry: Entry) {
	return (
		summary(entry) &&
		(entry.keepVersion === undefined || entry.keepVersion === true) &&
		isString(entry.body) &&
		byteLength(entry.body) <= 16384 &&
		Array.isArray(entry.info) &&
		entry.info.length <= 8 &&
		entry.info.every((fact) => isString(fact.label) && isString(fact.value))
	);
}

function confirmed(input: Change, result: Library) {
	const { pages, current } = result;

	if (
		result.actor !== input.actor ||
		result.world !== input.world ||
		(result.canEdit !== true && result.canEdit !== false) ||
		(result.archived !== undefined && (result.archived !== true || result.canEdit)) ||
		(input.op && !result.canEdit) ||
		(input.action !== 'history' && (result.previous !== undefined || result.more !== undefined)) ||
		!Array.isArray(pages) ||
		pages.length > pageLimit ||
		!pages.every(summary) ||
		new Set(pages.map((page) => page.page)).size !== pages.length
	)
		return false;

	if (input.action === 'list') return !current;

	if (input.action === 'delete') return !current && !pages.some((page) => page.page === input.page);

	if (!current || (input.page && current.page !== input.page) || !validEntry(current)) return false;

	const item = pages.find((page) => page.page === current.page);

	if (
		!item ||
		item.revision !== current.revision ||
		item.title !== current.title ||
		item.updatedAt !== current.updatedAt
	)
		return false;

	if (input.action === 'history') {
		const { previous, more } = result;

		if (
			current.revision !== input.revision ||
			!isString(current.updatedAt) ||
			!Number.isFinite(Date.parse(current.updatedAt)) ||
			(more !== true && more !== false)
		)
			return false;

		if (previous === undefined) return !input.before && !more;

		return (
			validEntry(previous) &&
			isString(previous.updatedAt) &&
			Number.isFinite(Date.parse(previous.updatedAt)) &&
			previous.keepVersion === true &&
			previous.page === current.page &&
			previous.revision >= current.page &&
			previous.revision < current.revision &&
			(!input.before || previous.revision < input.before)
		);
	}

	if (
		input.op &&
		(input.keepVersion !== current.keepVersion ||
			(input.revision && current.revision <= input.revision))
	)
		return false;

	return (
		!input.content || JSON.stringify(content(current)) === JSON.stringify(content(input.content))
	);
}

export async function memberLore(input: Change, signal: AbortSignal) {
	const result = await procedure<Change, Library>(
		api.MemberLoreNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	return confirmed(input, result) ? result : undefined;
}
