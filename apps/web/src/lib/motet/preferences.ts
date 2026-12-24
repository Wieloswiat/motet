import type { CompileOptions, ReaderPrefs } from '@motet/design/engine';

export type ThemeChoice = 'system' | 'world' | 'light' | 'dark';

export type ReadingFont = NonNullable<ReaderPrefs['readingFont']>;

export const TEXT_SIZE = { min: 85, max: 150, step: 5 } as const;

export type ParagraphChoice = 'world' | 'spaced' | 'indented';

export type DensityChoice = 'world' | 'comfortable' | 'standard' | 'compact';

export interface StoredPreferences {
	theme: ThemeChoice;
	highContrast: boolean;
	readingFont: ReadingFont;
	textSize: number;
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
	highContrast: false,
	readingFont: 'world',
	textSize: 100,
	plain: false,
	decoration: 'on',
	plainDisplay: false,
	paragraphs: 'world',
	density: 'world',
	reduceMotion: false,
	reduceTransparency: false,
	hideCounts: false,
	focus: false
};

const VALID_THEMES: readonly ThemeChoice[] = ['world', 'system', 'light', 'dark'];
const VALID_FONTS: readonly ReadingFont[] = ['world', 'serif', 'sans', 'system'];
const VALID_PARAGRAPHS: readonly ParagraphChoice[] = ['world', 'spaced', 'indented'];
const VALID_DENSITIES: readonly DensityChoice[] = ['world', 'comfortable', 'standard', 'compact'];

function textSize(value?: number): number {
	return value !== undefined &&
		Number.isInteger(value) &&
		value >= TEXT_SIZE.min &&
		value <= TEXT_SIZE.max &&
		(value - TEXT_SIZE.min) % TEXT_SIZE.step === 0
		? value
		: DEFAULT_PREFERENCES.textSize;
}

/** Parse a URL-encoded JSON cookie value into validated reader preferences. */
export function parsePreferencesCookie(raw: string | undefined): StoredPreferences {
	if (!raw) return { ...DEFAULT_PREFERENCES };

	try {
		const parsed: Partial<Omit<StoredPreferences, 'theme'>> & { theme?: string } = JSON.parse(
			decodeURIComponent(raw)
		);

		// Earlier cookies pinned contrast and mode together.
		const theme =
			parsed.theme === 'contrast-light'
				? 'light'
				: parsed.theme === 'contrast-dark'
					? 'dark'
					: parsed.theme;

		return {
			theme: VALID_THEMES.find((mode) => mode === theme) ?? DEFAULT_PREFERENCES.theme,
			highContrast:
				parsed.highContrast === true ||
				parsed.theme === 'contrast-light' ||
				parsed.theme === 'contrast-dark',
			readingFont:
				VALID_FONTS.find((font) => font === parsed.readingFont) ?? DEFAULT_PREFERENCES.readingFont,
			textSize: textSize(parsed.textSize),
			plain: parsed.plain === true,
			decoration: parsed.decoration === 'off' ? 'off' : 'on',
			plainDisplay: parsed.plainDisplay === true,
			paragraphs:
				VALID_PARAGRAPHS.find((style) => style === parsed.paragraphs) ??
				DEFAULT_PREFERENCES.paragraphs,
			density:
				VALID_DENSITIES.find((density) => density === parsed.density) ??
				DEFAULT_PREFERENCES.density,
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

function rootAttributes(prefs: StoredPreferences) {
	const { theme, highContrast } = prefs;
	const pinned = theme === 'light' || theme === 'dark';

	return {
		'data-theme': pinned ? (highContrast ? `contrast-${theme}` : theme) : null,
		'data-contrast': highContrast ? 'high' : null,
		'data-reading-font': prefs.readingFont === 'world' ? null : prefs.readingFont,
		'data-density': prefs.density === 'world' ? null : prefs.density,
		'data-paragraphs': prefs.paragraphs === 'world' ? null : prefs.paragraphs,
		'data-reduce-motion': prefs.reduceMotion ? '' : null,
		'data-reduce-transparency': prefs.reduceTransparency ? '' : null,
		'data-hide-counts': prefs.hideCounts ? 'on' : null,
		'data-focus': prefs.focus ? 'on' : null
	};
}

/** Render the validated cookie on `<html>` before World scopes mount. */
export function htmlAttributesFor(prefs: StoredPreferences): string {
	const attrs: string[] = [];

	for (const [name, value] of Object.entries(rootAttributes(prefs))) {
		if (value !== null) attrs.push(` ${name}="${value}"`);
	}

	if (prefs.textSize !== DEFAULT_PREFERENCES.textSize) {
		attrs.push(` style="--text-scale:${prefs.textSize / 100}"`);
	}

	return attrs.join('');
}

/** Convert stored preferences into Motet engine compileWorld() options. */
export function toCompileOptions(prefs: StoredPreferences): CompileOptions {
	const { theme, highContrast, textSize, density, ...reader } = prefs;

	const opts: CompileOptions = {
		reader: {
			...reader,
			textScale: textSize / 100,
			coarse: typeof window !== 'undefined' && window.matchMedia('(pointer: coarse)').matches,
			density: density === 'world' ? undefined : density
		}
	};

	if (theme === 'light' || theme === 'dark') {
		opts.mode = theme;
		opts.contrast = 'standard';
	} else if (theme === 'world' && !prefs.plain) {
		opts.mode = 'world';
	}

	if (highContrast) opts.contrast = 'high';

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

	for (const [name, value] of Object.entries(rootAttributes(prefs))) {
		// Rewriting data-theme would trigger a second compilation in every mounted World.
		if (root.getAttribute(name) === value) continue;

		if (value === null) root.removeAttribute(name);
		else root.setAttribute(name, value);
	}

	if (prefs.textSize === DEFAULT_PREFERENCES.textSize) root.style.removeProperty('--text-scale');
	else root.style.setProperty('--text-scale', String(prefs.textSize / 100));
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
