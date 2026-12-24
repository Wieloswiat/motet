import { parsePreferencesCookie, PREFS_COOKIE } from '#lib/motet/preferences.js';
import { readWorldReaders, WORLD_READER_COOKIE } from '#lib/motet/theme-reader.js';
import type { LayoutServerLoad } from './$types';

export const load: LayoutServerLoad = ({ cookies }) => ({
	reader: parsePreferencesCookie(cookies.get(PREFS_COOKIE)),
	worldReaders: readWorldReaders(cookies.get(WORLD_READER_COOKIE, { decode: (raw) => raw }))
});
