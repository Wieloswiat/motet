import { createContext } from 'svelte';
import type { StoredPreferences, ThemeChoice } from './preferences.js';
import { storedWorldDid } from './world-name.js';

export interface WorldReader {
	mode?: ThemeChoice;
	plain?: boolean;
	hideDecoration?: boolean;
}

export const [getWorldReader, setWorldReader] = createContext<{
	readonly defaults: StoredPreferences;
	readonly current: WorldReader;
	readonly issue: string;
	change(value: WorldReader): void;
}>();

// A local choice may remove decoration but cannot undo global accessibility choices.
export function forWorld(defaults: StoredPreferences, overrides: WorldReader): StoredPreferences {
	return {
		...defaults,
		theme: overrides.mode ?? defaults.theme,
		plain: defaults.plain || overrides.plain === true,
		decoration: overrides.hideDecoration ? 'off' : defaults.decoration
	};
}

export const WORLD_READER_COOKIE = 'motet_world_reader';
const MAX_COOKIE_SIZE = 3600;

// Only explicit settings for public Worlds go here. Key them by DID, never a reassignable handle.
interface Entry extends WorldReader {
	did: string;
}

function entry(did: string, value: WorldReader): Entry {
	const { mode } = value;

	return {
		did,
		mode:
			mode === 'world' || mode === 'system' || mode === 'light' || mode === 'dark'
				? mode
				: undefined,
		plain: value.plain === true || undefined,
		hideDecoration: value.hideDecoration === true || undefined
	};
}

export function readWorldReaders(raw: string | undefined): Entry[] {
	if (!raw || raw.length > MAX_COOKIE_SIZE) return [];

	try {
		const data: Partial<Entry>[] = JSON.parse(decodeURIComponent(raw));

		if (!Array.isArray(data)) return [];

		const settings: Entry[] = [];

		for (const value of data) {
			if (storedWorldDid(value?.did)) settings.push(entry(value.did, value));
		}

		return settings;
	} catch {
		return [];
	}
}

function browserCookie(): string | undefined {
	const prefix = `${WORLD_READER_COOKIE}=`;

	return document.cookie
		.split('; ')
		.find((part) => part.startsWith(prefix))
		?.slice(prefix.length);
}

export function browserWorldReaders(): Entry[] {
	return readWorldReaders(browserCookie());
}

export function saveWorldReader(did: string, value: WorldReader): Entry[] {
	const settings = browserWorldReaders().filter((saved) => saved.did !== did);
	const next = entry(did, value);

	if (next.mode || next.plain || next.hideDecoration) settings.push(next);
	const encoded = encodeURIComponent(JSON.stringify(settings));

	if (!storedWorldDid(did) || encoded.length > MAX_COOKIE_SIZE)
		throw new Error('Cannot store these settings');

	// Cards outside /w need this override too; clear the old narrower copy before moving it.
	document.cookie = `${WORLD_READER_COOKIE}=; Path=/w; Max-Age=0; SameSite=Lax; Secure`;
	document.cookie = `${WORLD_READER_COOKIE}=${encoded}; Path=/; Max-Age=31536000; SameSite=Lax; Secure`;

	if (browserCookie() !== encoded) throw new Error('Browser did not store these settings');

	return settings;
}
