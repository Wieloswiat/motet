import type { Handle } from '@sveltejs/kit/hooks';
import { htmlAttributesFor, parsePreferencesCookie, PREFS_COOKIE } from '#lib/motet/preferences.js';

export const handle: Handle = async ({ event, resolve }) => {
	const prefs = parsePreferencesCookie(event.cookies.get(PREFS_COOKIE));
	const htmlAttrs = htmlAttributesFor(prefs);

	return resolve(event, {
		transformPageChunk: ({ html }) => html.replace('%motet.htmlAttrs%', htmlAttrs)
	});
};
