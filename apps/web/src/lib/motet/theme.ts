import {
	compileWorld,
	defaultRecord,
	presets,
	type Compiled,
	type Hex,
	type WorldRecord
} from '@motet/design/engine';
import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { isString } from '#lib/text.js';
import { toCompileOptions, type StoredPreferences } from './preferences.js';

export const themeLabels = {
	motet: ['Motet', 'Quiet and round, no ornament'],
	vellum: ['Court', 'Gilt frames, classical serif'],
	hollow: ['Gothic', 'Near black, slow fades'],
	ashfall: ['Wasteland', 'Stencil type, rust and grain'],
	neon: ['Neon', 'Clipped panels, technical type'],
	kepler: ['Relay', 'Amber terminal light'],
	ledger: ['Operations', 'Dense, plain, tabular']
} as const;

const starts = Object.keys(themeLabels);

export function themeLabel(preset: string) {
	return Object.entries(themeLabels).find(([key]) => key === preset)?.[1][0] ?? 'Motet';
}

export const choices = {
	mode: ['light', 'dark'],
	display: [
		'motet',
		'motet-condensed',
		'source-serif',
		'oxanium',
		'big-shoulders-stencil',
		'cormorant',
		'grenze-gotisch',
		'archivo',
		'mono'
	],
	reading: ['serif', 'sans'],
	paragraphs: ['spaced', 'indented'],
	density: ['comfortable', 'standard', 'compact'],
	corner: ['round', 'squircle', 'bevel', 'square'],
	ornament: ['none', 'rule', 'fade', 'filigree', 'segment'],
	finish: ['matte', 'satin', 'sheen']
} as const;

function pick<T extends string>(keys: readonly T[], value: string | undefined) {
	return keys.find((key) => key === value);
}

function colour(value: unknown): value is Hex {
	return isString(value) && /^#[a-fA-F0-9]{6}$/.test(value);
}

export function startingTheme(key: string): WorldRecord {
	return presets[pick(starts, key) ?? 'motet'] ?? defaultRecord;
}

// A projection may include fields this client has never seen. Never spread it into
// the engine: imagery, custom paths and palette overrides are not part of this contract.
export function themeRecord(theme?: defs.Theme): WorldRecord {
	if (!theme) return defaultRecord;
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
					level: set === 'none' ? 0 : set === 'filigree' ? 3 : 1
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

/** Compile both system palettes before paint. Only engine output enters CSS, never a DID or World name. */
export function worldSheet(theme: defs.Theme | undefined, prefs: StoredPreferences) {
	const record = prefs.plain ? defaultRecord : themeRecord(theme);
	const options = toCompileOptions(prefs);
	const mode = options.mode === 'world' ? record.palette.mode : options.mode;
	const base = compileWorld(record, { ...options, mode: mode ?? 'light' });

	const rule = (result: Compiled, omit?: Compiled) =>
		`[data-live-world]{color-scheme:${result.mode};${declarations(result.vars, omit?.vars)}}`;

	let css = rule(base);
	const dark = !mode ? compileWorld(record, { ...options, mode: 'dark' }) : undefined;

	if (dark) css += `@media (prefers-color-scheme:dark){${rule(dark, base)}}`;

	if (!prefs.highContrast) {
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
