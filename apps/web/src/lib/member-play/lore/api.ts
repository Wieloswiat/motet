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

function confirmed(input: Change, result: Library) {
	const { pages, current } = result;

	if (
		result.actor !== input.actor ||
		result.world !== input.world ||
		(result.canEdit !== true && result.canEdit !== false) ||
		!Array.isArray(pages) ||
		pages.length > pageLimit ||
		!pages.every(summary) ||
		new Set(pages.map((page) => page.page)).size !== pages.length
	)
		return false;

	if (input.action === 'list') return !current;

	if (input.action === 'delete') return !current && !pages.some((page) => page.page === input.page);

	if (
		!current ||
		(input.page && current.page !== input.page) ||
		!summary(current) ||
		!isString(current.body) ||
		byteLength(current.body) > 16384 ||
		!Array.isArray(current.info) ||
		current.info.length > 8 ||
		!current.info.every((fact) => isString(fact.label) && isString(fact.value))
	)
		return false;

	const item = pages.find((page) => page.page === current.page);

	if (!item || item.revision !== current.revision || item.title !== current.title) return false;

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
