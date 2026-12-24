import { validWorldHandle } from '#lib/motet/world-name.js';

/** An explicit address opens a World. Bare fragments, including dotted names, remain searchable. */
export function worldAddress(query: string): string | null {
	const text = query.trim();

	if (/^did:[a-z0-9]+:[a-zA-Z0-9._:-]+$/.test(text)) return text;

	if (!text.startsWith('@')) return null;

	const handle = text.slice(1);

	return validWorldHandle(handle) ? handle : null;
}
