import { createContext } from 'svelte';
import { isString } from '#lib/text.js';
import type { Filters } from './api.js';

// null is a visitor. undefined means the signed-in reader's filters aren't available yet.
export const [readerFilters, setReaderFilters] = createContext<() => Filters | null | undefined>();

// Use one channel per document: postMessage skips the sender. A report dialog can
// defer its own refresh until close without keeping another tab's reader open.
let updates: BroadcastChannel | undefined;

export function safetyUpdates() {
	return (updates ??= new BroadcastChannel('motet:safety'));
}

export function recordObject(value: unknown): value is object {
	// oxlint-disable-next-line anti-slop/no-runtime-typeof -- Untrusted AT record.
	return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function selfLabels({ record }: Item): string[] {
	if (!recordObject(record) || !('labels' in record)) return [];
	const { labels } = record;

	if (
		!recordObject(labels) ||
		('$type' in labels && labels.$type !== 'com.atproto.label.defs#selfLabels') ||
		!('values' in labels) ||
		!Array.isArray(labels.values)
	)
		return ['!hide'];

	return labels.values.map((entry) =>
		recordObject(entry) &&
		'val' in entry &&
		isString(entry.val) &&
		entry.val &&
		entry.val === entry.val.trim()
			? entry.val
			: '!hide'
	);
}

export interface Item {
	author?: string;
	text: string;
	record?: unknown;
	content?: boolean;
	spoiler?: boolean;
}

export function visibility(filters: Filters | null | undefined, item: Item) {
	if (filters === undefined) return 'pending';
	const labels = selfLabels(item);
	const { author, text, content, spoiler } = item;

	if (
		(author && filters?.blocked.includes(author)) ||
		labels.includes('!hide') ||
		labels.includes('hidden') ||
		(!filters && labels.includes('!no-unauthenticated'))
	)
		return 'hidden';
	const special = spoiler || labels.includes('spoiler');

	const warning =
		content || labels.some((value) => !['spoiler', '!no-unauthenticated', 'bot'].includes(value));

	if ((special && filters?.spoilers === 'hide') || (warning && filters?.content === 'hide'))
		return 'hidden';
	const reasons = [];

	if (author && filters?.muted.includes(author)) reasons.push('From someone you muted');

	if (filters?.words.length) {
		const lower = text.normalize().toLowerCase();

		if (filters.words.some((word) => lower.includes(word.normalize().toLowerCase())))
			reasons.push('Muted word');
	}

	if (warning && (filters?.content !== 'show' || labels.includes('!warn')))
		reasons.push('Content warning');

	if (special) reasons.push('Spoiler');

	return reasons.join(' · ') || 'show';
}
