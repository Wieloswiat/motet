import type { CompileOptions, ReaderPrefs } from '@motet/design/engine';

export type ThemeChoice = 'system' | 'light' | 'dark' | 'contrast-light' | 'contrast-dark';

export type ParagraphChoice = 'world' | 'spaced' | 'indented';

export type DensityChoice = 'comfortable' | 'standard' | 'compact';

export interface StoredPreferences {
	theme: ThemeChoice;
	plain: boolean;
	decoration: 'on' | 'off';
	plainDisplay: boolean;
	paragraphs: ParagraphChoice;
	density: DensityChoice;
	reduceMotion: boolean;
	reduceTransparency: boolean;
	hideCounts: boolean;
	focus: boolean;
}

export const PREFS_COOKIE = 'motet_reader';

export const DEFAULT_PREFERENCES: StoredPreferences = {
	theme: 'system',
	plain: false,
	decoration: 'on',
	plainDisplay: false,
	paragraphs: 'world',
	density: 'standard',
	reduceMotion: false,
	reduceTransparency: false,
	hideCounts: false,
	focus: false
};

const VALID_THEMES: readonly ThemeChoice[] = [
	'system',
	'light',
	'dark',
	'contrast-light',
	'contrast-dark'
];

const VALID_PARAGRAPHS: readonly ParagraphChoice[] = ['world', 'spaced', 'indented'];
const VALID_DENSITIES: readonly DensityChoice[] = ['comfortable', 'standard', 'compact'];

function matchTheme(value: string | boolean | undefined): ThemeChoice {
	return VALID_THEMES.find((entry) => entry === value) ?? DEFAULT_PREFERENCES.theme;
}

function matchParagraphs(value: string | boolean | undefined): ParagraphChoice {
	return VALID_PARAGRAPHS.find((entry) => entry === value) ?? DEFAULT_PREFERENCES.paragraphs;
}

function matchDensity(value: string | boolean | undefined): DensityChoice {
	return VALID_DENSITIES.find((entry) => entry === value) ?? DEFAULT_PREFERENCES.density;
}

interface RawPreferences {
	theme?: string | boolean;
	plain?: string | boolean;
	decoration?: string | boolean;
	plainDisplay?: string | boolean;
	paragraphs?: string | boolean;
	density?: string | boolean;
	reduceMotion?: string | boolean;
	reduceTransparency?: string | boolean;
	hideCounts?: string | boolean;
	focus?: string | boolean;
}

/** Parse a URL-encoded JSON cookie value into validated reader preferences. */
export function parsePreferencesCookie(raw: string | undefined): StoredPreferences {
	if (!raw) return { ...DEFAULT_PREFERENCES };

	try {
		const parsed: RawPreferences = JSON.parse(decodeURIComponent(raw));

		return {
			theme: matchTheme(parsed.theme),
			plain: parsed.plain === true,
			decoration: parsed.decoration === 'off' ? 'off' : 'on',
			plainDisplay: parsed.plainDisplay === true,
			paragraphs: matchParagraphs(parsed.paragraphs),
			density: matchDensity(parsed.density),
			reduceMotion: parsed.reduceMotion === true,
			reduceTransparency: parsed.reduceTransparency === true,
			hideCounts: parsed.hideCounts === true,
			focus: parsed.focus === true
		};
	} catch {
		return { ...DEFAULT_PREFERENCES };
	}
}

/** Serialize preferences for the first-party cookie. */
export function serializePreferencesCookie(prefs: StoredPreferences): string {
	return encodeURIComponent(JSON.stringify(prefs));
}

/** Render root `<html>` attributes on SSR so first paint matches persisted preferences without flash. */
export function htmlAttributesFor(prefs: StoredPreferences): string {
	const attrs: string[] = [];

	if (prefs.theme !== 'system') attrs.push(`data-theme="${prefs.theme}"`);

	if (prefs.reduceMotion) attrs.push('data-reduce-motion=""');

	if (prefs.reduceTransparency) attrs.push('data-reduce-transparency=""');

	if (prefs.hideCounts) attrs.push('data-hide-counts="on"');

	if (prefs.focus) attrs.push('data-focus="on"');

	return attrs.length > 0 ? ` ${attrs.join(' ')}` : '';
}

/** Convert stored preferences into Motet engine compileWorld() options. */
export function toCompileOptions(prefs: StoredPreferences): CompileOptions {
	const reader: ReaderPrefs = {
		plain: prefs.plain,
		decoration: prefs.decoration,
		plainDisplay: prefs.plainDisplay,
		paragraphs: prefs.paragraphs,
		density: prefs.density,
		reduceMotion: prefs.reduceMotion,
		reduceTransparency: prefs.reduceTransparency,
		hideCounts: prefs.hideCounts,
		focus: prefs.focus
	};

	const opts: CompileOptions = { reader };

	if (prefs.theme === 'light' || prefs.theme === 'contrast-light') opts.mode = 'light';
	else if (prefs.theme === 'dark' || prefs.theme === 'contrast-dark') opts.mode = 'dark';

	if (prefs.theme === 'contrast-light' || prefs.theme === 'contrast-dark') opts.contrast = 'high';
	else if (prefs.theme === 'light' || prefs.theme === 'dark') opts.contrast = 'standard';

	return opts;
}

type Listener = (prefs: StoredPreferences) => void;

const listeners = new Set<Listener>();
let current: StoredPreferences | null = null;

function readBrowserCookie(): string | undefined {
	if (typeof document === 'undefined') return undefined;

	for (const part of document.cookie.split(';')) {
		const trimmed = part.trim();

		if (trimmed.startsWith(`${PREFS_COOKIE}=`)) {
			return trimmed.slice(PREFS_COOKIE.length + 1);
		}
	}

	return undefined;
}

function applyRootAttributes(prefs: StoredPreferences): void {
	if (typeof document === 'undefined') return;
	const root = document.documentElement;

	if (prefs.theme === 'system') root.removeAttribute('data-theme');
	else root.setAttribute('data-theme', prefs.theme);

	if (prefs.reduceMotion) root.setAttribute('data-reduce-motion', '');
	else root.removeAttribute('data-reduce-motion');

	if (prefs.reduceTransparency) root.setAttribute('data-reduce-transparency', '');
	else root.removeAttribute('data-reduce-transparency');

	if (prefs.hideCounts) root.setAttribute('data-hide-counts', 'on');
	else root.removeAttribute('data-hide-counts');

	if (prefs.focus) root.setAttribute('data-focus', 'on');
	else root.removeAttribute('data-focus');
}

export function getPreferences(): StoredPreferences {
	current ??= parsePreferencesCookie(readBrowserCookie());

	return current;
}

export function updatePreferences(patch: Partial<StoredPreferences>): StoredPreferences {
	const next: StoredPreferences = { ...getPreferences(), ...patch };

	current = next;
	applyRootAttributes(next);

	if (typeof document !== 'undefined') {
		document.cookie = `${PREFS_COOKIE}=${serializePreferencesCookie(next)}; Path=/; Max-Age=31536000; SameSite=Lax`;
	}

	for (const listener of listeners) {
		listener(next);
	}

	return next;
}

export function subscribePreferences(listener: Listener): () => void {
	listeners.add(listener);

	return () => {
		listeners.delete(listener);
	};
}
