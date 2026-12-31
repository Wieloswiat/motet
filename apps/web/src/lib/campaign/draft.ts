import { byteLength } from '#lib/text.js';
import type { Content, Entry } from './api.js';

// A wall-clock edit uses the device zone on the chosen date, not today's
// offset. Keep the original instant and offset on a title- or text-only edit.
function localTime(start?: string) {
	if (!start) return '';
	const date = new Date(start);

	return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}

export function scheduled(time: string, previous?: string) {
	if (!time) return undefined;

	if (time === localTime(previous)) return previous;
	const date = new Date(time);

	// The browser silently moves a nonexistent time across a daylight-saving gap.
	if (!Number.isFinite(date.getTime()) || time !== localTime(time)) return undefined;
	const offset = -date.getTimezoneOffset();
	const hours = String(Math.floor(Math.abs(offset) / 60)).padStart(2, '0');
	const minutes = String(Math.abs(offset) % 60).padStart(2, '0');

	return `${time}:00${offset < 0 ? '-' : '+'}${hours}:${minutes}`;
}

export function begin(kind: string, entry?: Entry) {
	const value: Content = entry
		? { ...entry.content, links: [...entry.content.links] }
		: { kind, title: '', body: '', links: [], pinned: kind === 'announcement' ? false : undefined };

	const time = localTime(value.startsAt);

	return {
		value,
		time,
		id: entry?.id,
		revision: entry?.revision,
		original: JSON.stringify([value, time])
	};
}

export type Draft = ReturnType<typeof begin>;

export function prepare({ value, time }: Draft): Content {
	return {
		...value,
		title: value.title.trim(),
		links: [...value.links],
		date: value.date || undefined,
		startsAt: scheduled(time, value.startsAt),
		fromName: value.fromName?.trim(),
		toName: value.toName?.trim()
	};
}

export function problem(input: Content, titles: Map<string, string>) {
	if (!input.title || byteLength(input.title) > 240) return 'Enter a title up to 240 bytes.';

	if (byteLength(input.body) > 8192) return 'Shorten the text to 8,192 bytes or fewer.';

	if (input.kind === 'event' && !input.date) return 'Choose a date for the event.';

	if (input.kind === 'session' && !input.startsAt)
		return 'Choose an existing time in your device’s time zone.';

	if (
		input.kind === 'relationship' &&
		(!input.fromName ||
			!input.toName ||
			input.fromName === input.toName ||
			byteLength(input.fromName) > 120 ||
			byteLength(input.toName) > 120)
	)
		return 'Enter two different names, up to 120 bytes each.';

	if (input.links.some((id) => !titles.has(id))) return 'Remove links to unavailable entries.';

	return '';
}

// Follow incoming journal links only. The owner can unlink other kinds
// after an author leaves, but cannot rewrite that player's journals.
export function blockedLinks(draft: Draft, entries: Entry[]) {
	const ids = new Set<string>();

	if (!draft.id) return ids;
	ids.add(draft.id);

	if (draft.value.kind !== 'journal') return ids;
	const incoming = new Map<string, string[]>();

	for (const { id, content } of entries) {
		if (content.kind !== 'journal') continue;

		for (const link of content.links) {
			const sources = incoming.get(link);

			if (sources) sources.push(id);
			else incoming.set(link, [id]);
		}
	}

	for (const target of ids) {
		for (const source of incoming.get(target) ?? []) ids.add(source);
	}

	return ids;
}
