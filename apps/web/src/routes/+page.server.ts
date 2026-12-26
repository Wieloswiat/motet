import { parsePreferencesCookie, PREFS_COOKIE } from '#lib/motet/preferences.js';
import { readWorldReaders, WORLD_READER_COOKIE } from '#lib/motet/theme-reader.js';
import { signupHost } from '#lib/server/appview.js';
import { listWorlds } from './worlds.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent, request, cookies }) => {
	const account = parent();

	const [{ session, sessionUnavailable, playerDomain }, yours, discover] = await Promise.all([
		account,
		account.then(({ session }) => session && listWorlds(request, { mine: true }, 4)),
		listWorlds(request, { archived: false }, 24)
	]);

	return {
		reader: parsePreferencesCookie(cookies.get(PREFS_COOKIE)),
		worldReaders: readWorldReaders(cookies.get(WORLD_READER_COOKIE, { decode: (raw) => raw })),
		now: Date.now(),
		offerSignup: !session && !sessionUnavailable && !!playerDomain && !!signupHost(),
		yours: yours === 'invalid' ? null : yours,
		discover: discover === 'invalid' ? null : discover
	};
};
