import {
	compileWorld,
	defaultRecord,
	presets,
	type CompileOptions,
	type Compiled,
	type WorldRecord
} from '@motet/design/engine';
import { MediaQuery } from 'svelte/reactivity';
import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { advancedRecord, choices, colour, editorTheme, fields } from './theme-advanced.js';
import { toCompileOptions, type StoredPreferences } from './preferences.js';

/** The starting themes, in the order the editor lists them. */
export const starts = ['motet', 'vellum', 'hollow', 'ashfall', 'neon', 'kepler', 'ledger'] as const;

export function themeLabel(preset: string) {
	return startingTheme(preset).name;
}

/** Records come back from a repo with their keys in another order. */
function canonical(theme: defs.Theme | undefined): string {
	// JSON.stringify types every replacer value as any.
	return JSON.stringify(theme ?? { preset: 'motet' }, (_key, value) =>
		fields(value) && !Array.isArray(value)
			? Object.fromEntries(Object.entries(value).toSorted(([a], [b]) => (a < b ? -1 : 1)))
			: value
	);
}

export function sameTheme(a: defs.Theme | undefined, b: defs.Theme | undefined): boolean {
	return canonical(a) === canonical(b);
}

/** An edited copy is no longer the starting theme it came from. */
export function themeName(theme: defs.Theme | undefined): string {
	const preset = theme?.preset ?? 'motet';

	return sameTheme(theme, { preset }) ? themeLabel(preset) : 'Custom';
}

export { choices };

function pick<T extends string>(keys: readonly T[], value: string | undefined) {
	return keys.find((key) => key === value);
}

/** Return a fresh draft or refuse an invalid message without disturbing the current draft. */
// oxlint-disable-next-line anti-slop/no-unknown-parameters -- The Theme Creator sends a structured clone, not a trusted WorldRecord.
export function recordTheme(record: unknown, preset = 'motet'): defs.Theme | undefined {
	if (!fields(record)) return;

	return editorTheme(record, pick(starts, preset) ?? 'motet');
}

function level(set: string) {
	return set === 'none' ? 0 : set === 'filigree' ? 3 : 1;
}

/** A quick choice replaces the geometry or custom paths that would otherwise hide the change. */
export function chooseTheme(theme: defs.Theme | undefined, key: string, value: string): defs.Theme {
	const current = theme ?? { preset: 'motet' };
	const named = Object.entries(choices).find(([name]) => name === key)?.[1];

	const accepted =
		key === 'primary' || key === 'secondary'
			? colour(value)
			: named?.some((option) => option === value);

	if (!accepted) return current;
	const next = { ...current, [key]: value };
	const advanced = current.advanced;

	if (advanced && key === 'corner') {
		next.advanced = {
			...advanced,
			// oxlint-disable-next-line anti-slop/no-shape-in-symbol-names -- World theme field.
			shape: { ...advanced.shape, scale: 100, profile: 'even' }
		};
	}

	if (advanced && key === 'ornament') {
		next.advanced = {
			...advanced,
			ornament: {
				edge: advanced.ornament?.edge,
				dropCap: advanced.ornament?.dropCap,
				level: level(value)
			}
		};
	}

	return next;
}

export function startingTheme(key: string): WorldRecord {
	return structuredClone(presets[pick(starts, key) ?? 'motet'] ?? defaultRecord);
}

/** Legacy records inherit the preset. An advanced theme uses the engine's own defaults. */
export function themeRecord(theme?: defs.Theme): WorldRecord {
	if (!theme) return structuredClone(defaultRecord);

	if (fields(theme.advanced)) {
		const record = advancedRecord(theme.advanced, theme);

		if (record) return record;
	}

	const base = startingTheme(theme.preset);
	const set = pick(choices.ornament, theme.ornament);
	const corner = pick(choices.corner, theme.corner);

	return {
		name: 'World',
		palette: {
			...base.palette,
			primary: colour(theme.primary) ? theme.primary : base.palette.primary,
			secondary: colour(theme.secondary) ? theme.secondary : base.palette.secondary,
			mode: pick(choices.mode, theme.mode) ?? base.palette.mode ?? 'light'
		},
		type: {
			...base.type,
			display: pick(choices.display, theme.display) ?? base.type?.display,
			reading: pick(choices.reading, theme.reading) ?? base.type?.reading,
			paragraphs: pick(choices.paragraphs, theme.paragraphs) ?? base.type?.paragraphs ?? 'spaced'
		},
		density: pick(choices.density, theme.density) ?? base.density,
		// The engine's fixed key describes corner geometry.
		// oxlint-disable-next-line anti-slop/no-shape-in-symbol-names
		shape:
			corner && corner !== base.shape?.corner
				? { ...base.shape, corner, scale: 100, profile: 'even' }
				: base.shape,
		material: {
			...base.material,
			finish: pick(choices.finish, theme.finish) ?? base.material?.finish
		},
		ornament: set
			? {
					set: set === 'none' ? 'rule' : set,
					level: level(set)
				}
			: base.ornament,
		motion: base.motion,
		icons: base.icons,
		composition: base.composition
	};
}

export function declarations(vars: Compiled['vars'], unchanged?: Compiled['vars']): string {
	return Object.entries(vars)
		.filter(([key, value]) => unchanged?.[key] !== value)
		.map(([key, value]) => `--${key}:${value};`)
		.join('');
}

// The engine reads these device settings in addition to the explicit theme and reader options.
export function themeMedia() {
	const motion = new MediaQuery('(prefers-reduced-motion: reduce)');
	const transparency = new MediaQuery('(prefers-reduced-transparency: reduce)');
	const coarse = new MediaQuery('(pointer: coarse)');

	return () => [motion.current, transparency.current, coarse.current];
}

/** Keep one result per mounted layout or card. Navigation can replace a projection without changing its theme. */
export function rememberTheme<T>(
	compile: (record: WorldRecord, options: CompileOptions) => T,
	media = themeMedia()
) {
	let last: { key: string; result: T } | undefined;

	return (record: WorldRecord, options: CompileOptions) => {
		const key = JSON.stringify([record, options, media()]);

		if (last?.key !== key) last = { key, result: compile(record, options) };

		return last.result;
	};
}

export function createWorldSheet() {
	const sheet = rememberTheme(compileSheet);

	return (theme: defs.Theme | undefined, prefs: StoredPreferences) =>
		sheet(prefs.plain ? defaultRecord : themeRecord(theme), toCompileOptions(prefs));
}

/** Compile both system palettes before paint. Only engine output enters CSS, never a DID or World name. */
function compileSheet(record: WorldRecord, options: CompileOptions) {
	const mode = options.mode === 'world' ? record.palette.mode : options.mode;
	const base = compileWorld(record, { ...options, mode: mode ?? 'light' });

	const rule = (result: Compiled, omit?: Compiled) =>
		`[data-live-world]{color-scheme:${result.mode};${declarations(result.vars, omit?.vars)}}`;

	let css = rule(base);
	const dark = !mode ? compileWorld(record, { ...options, mode: 'dark' }) : undefined;

	if (dark) css += `@media (prefers-color-scheme:dark){${rule(dark, base)}}`;

	if (options.contrast !== 'high') {
		const more = (result: Compiled) =>
			rule(compileWorld(record, { ...options, mode: result.mode, contrast: 'high' }), result);

		if (dark) {
			css += `@media (prefers-contrast:more) and (prefers-color-scheme:light){${more(base)}}`;
			css += `@media (prefers-contrast:more) and (prefers-color-scheme:dark){${more(dark)}}`;
		} else {
			css += `@media (prefers-contrast:more){${more(base)}}`;
		}
	}

	css += '@media (pointer:coarse){[data-live-world]{--control-h:44px}}';

	return { css, attrs: base.attrs, mode };
}
