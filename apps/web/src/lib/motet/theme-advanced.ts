import { defaultRecord, type Hex, type Ornament, type WorldRecord } from '@motet/design/engine';
import { pathData } from '@motet/design/world-path';
import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
import { isString } from '#lib/text.js';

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

export function colour(value: unknown): value is Hex {
	return isString(value) && /^#[a-fA-F0-9]{6}$/.test(value);
}

// A role is also a CSS variable name. Never treat a key from a record as one.
const roles = {
	ink: 'ink',
	inkMuted: 'ink-muted',
	lineStrong: 'line-strong',
	accent: 'accent',
	onAccent: 'on-accent',
	accentInk: 'accent-ink',
	onAccentSoft: 'on-accent-soft',
	ornament: 'ornament',
	focus: 'focus',
	canvas: 'canvas',
	surface: 'surface',
	surfaceRaised: 'surface-raised',
	accentSoft: 'accent-soft',
	ornamentSoft: 'ornament-soft'
};

// The projection and postMessage are both untrusted, even on our own origin.
interface Fields {
	// oxlint-disable-next-line anti-slop/no-unsafe-dictionary-type
	[field: string]: unknown;
}

type Check<T> = (value: unknown) => value is T;

export function fields(value: unknown): value is Fields {
	if (value === null || value === undefined) return false;
	const prototype = Object.getPrototypeOf(value);

	return prototype === Object.prototype || prototype === null;
}

function oneOf<const T extends string | number | boolean>(...options: T[]): Check<T> {
	return (value): value is T => options.some((option) => option === value);
}

function finite(value: unknown): value is number {
	return Number.isFinite(value);
}

function integer(min: number, max: number): Check<number> {
	return (value): value is number =>
		finite(value) && Number.isInteger(value) && value >= min && value <= max;
}

const percent = integer(0, 100);
const flag = oneOf(true, false);
const depth = oneOf(-2, -1, 0, 1, 2);

function pair<T>(check: Check<T>): Check<[T, T]> {
	return (value): value is [T, T] =>
		Array.isArray(value) && value.length === 2 && check(value[0]) && check(value[1]);
}

/** Leave absent groups out of the editor. An empty custom slot is not a vector. */
function section<T extends object>(group: T): T | undefined {
	return Object.values(group).some((value) => value !== undefined) ? group : undefined;
}

class ThemeReader {
	valid = true;
	pathBytes = 0;

	readonly wire: boolean;

	constructor(wire: boolean) {
		this.wire = wire;
	}

	read<T>(source: Fields, key: string, check: Check<T>): T | undefined {
		if (!Object.hasOwn(source, key)) return;
		const value = source[key];

		if (value === undefined || check(value)) return value;
		this.valid = false;
	}

	group(source: Fields, key: string) {
		return this.read(source, key, fields) ?? {};
	}

	colours(source: Fields) {
		const result: Record<string, Hex> = {};

		for (const [key, role] of Object.entries(roles)) {
			const value = this.read(source, this.wire ? key : role, colour);

			if (value) result[role] = value;
		}

		return section(result);
	}

	vector(custom: Fields, slot: string): Ornament | undefined {
		const vector = this.read(custom, slot, fields);

		if (!vector) return;
		const vb = this.read(vector, 'vb', pair(integer(1, 512)));
		const paths = this.read(vector, 'p', Array.isArray);
		const p: Ornament['p'] = [];

		if (!vb || !paths || paths.length < 1 || paths.length > 16) {
			this.valid = false;

			return;
		}

		for (const path of paths) {
			if (!fields(path)) break;
			const d = this.read(path, 'd', pathData);

			if (!d) break;
			this.pathBytes += d.length;

			if (this.pathBytes > 12_000) break;

			const stroke = this.wire
				? this.read(path, 'stroke', integer(1, 800))
				: this.read(path, 's', strokeWidth);

			const s = this.wire && stroke !== undefined ? stroke / 100 : stroke;

			const rule = this.read(
				path,
				'rule',
				this.wire ? oneOf('evenodd') : oneOf('evenodd', 'nonzero')
			);

			p.push({ d, s, rule, m: this.read(path, 'm', flag) });
		}

		if (p.length === paths.length) return { vb: [vb[0], vb[1]], p };
		this.valid = false;
	}
}

function strokeWidth(value: unknown): value is number {
	return finite(value) && value <= 8 && Math.round(value * 100) >= 1;
}

/** Engine v2 records are complete, not preset patches. The wire format keeps basic controls flat. */
export function advancedRecord(input: Fields, theme?: defs.Theme): WorldRecord | undefined {
	const source = new ThemeReader(!!theme);
	const read = source.read.bind(source);
	const palette = source.group(input, 'palette');
	const levels = source.group(palette, 'depth');
	const overrides = source.group(palette, 'overrides');
	const primary = read(theme ?? palette, 'primary', colour);

	if (!theme && !primary) return;
	const material = source.group(input, 'material');
	const corners = source.group(input, 'shape');
	const ornament = source.group(input, 'ornament');
	const custom = source.group(ornament, 'custom');

	const set = theme
		? read(theme, 'ornament', oneOf(...choices.ornament))
		: read(ornament, 'set', oneOf('rule', 'fade', 'filigree', 'segment'));

	const level = read(ornament, 'level', oneOf(0, 1, 2, 3));

	if (set === 'none' && level) return;
	const type = source.group(input, theme ? 'typography' : 'type');
	const icons = source.group(input, 'icons');
	const composition = source.group(input, 'composition');
	const imagery = source.group(input, 'imagery');
	const treatments = source.group(imagery, 'treatments');

	if (imagery.art !== undefined) return;
	const focus = read(imagery, 'focus', pair(percent));
	const range = read(imagery, 'range', pair(colour));

	const record: WorldRecord = {
		name: 'World',
		palette: {
			primary: primary ?? defaultRecord.palette.primary,
			secondary: read(theme ?? palette, 'secondary', colour),
			mode: read(theme ?? palette, 'mode', oneOf(...choices.mode)),
			neutral: read(palette, 'neutral', colour),
			scheme: read(
				palette,
				'scheme',
				oneOf('neutral', 'tonal', 'vibrant', 'expressive', 'fidelity', 'monochrome')
			),
			chroma: read(palette, 'chroma', integer(0, 200)),
			temperature: read(palette, 'temperature', integer(-100, 100)),
			depth: section({ light: read(levels, 'light', depth), dark: read(levels, 'dark', depth) }),
			overrides: section({
				light: source.colours(source.group(overrides, 'light')),
				dark: source.colours(source.group(overrides, 'dark'))
			})
		},
		material: section({
			finish: read(theme ?? material, 'finish', oneOf(...choices.finish)),
			grain: read(material, 'grain', oneOf(0, 1, 2, 3, 4)),
			tint: read(material, 'tint', integer(0, 12)),
			edge: read(material, 'edge', oneOf(0, 1, 2)),
			shadow: read(material, 'shadow', oneOf(0, 1, 2)),
			mica: read(material, 'mica', flag),
			sheet: read(material, 'sheet', oneOf('solid', 'veil', 'frosted'))
		}),
		// oxlint-disable-next-line anti-slop/no-shape-in-symbol-names -- Engine field.
		shape: section({
			corner: read(theme ?? corners, 'corner', oneOf(...choices.corner)),
			scale: read(corners, 'scale', integer(0, 150)),
			profile: read(corners, 'profile', oneOf('even', 'cut', 'clipped')),
			border: read(corners, 'border', oneOf('none', 'hairline', 'rule', 'heavy')),
			tone: read(corners, 'tone', oneOf('neutral', 'ornament')),
			frame: read(corners, 'frame', oneOf('none', 'double'))
		}),
		ornament: section({
			set: set === 'none' ? 'rule' : set,
			level: set === 'none' ? 0 : level,
			edge: read(ornament, 'edge', oneOf('fade', 'straight', 'torn', 'burned', 'arch')),
			dropCap: read(ornament, 'dropCap', flag),
			custom: section({
				motif: source.vector(custom, 'motif'),
				corner: source.vector(custom, 'corner'),
				flank: source.vector(custom, 'flank')
			})
		}),
		type: section({
			display: read(theme ?? type, 'display', oneOf(...choices.display)),
			reading: read(theme ?? type, 'reading', oneOf(...choices.reading)),
			paragraphs: read(theme ?? type, 'paragraphs', oneOf(...choices.paragraphs)),
			case: read(type, 'case', oneOf('none', 'upper')),
			tracking: read(type, 'tracking', integer(-40, 160)),
			weight: read(type, 'weight', integer(100, 900)),
			names: read(type, 'names', oneOf('ui', 'display')),
			numerals: read(type, 'numerals', oneOf('proportional', 'tabular', 'oldstyle'))
		}),
		icons: section({
			style: read(icons, 'style', oneOf('outlined', 'rounded', 'sharp')),
			weight: read(icons, 'weight', integer(200, 600))
		}),
		motion: section({
			character: read(
				source.group(input, 'motion'),
				'character',
				oneOf('standard', 'crisp', 'soft', 'eerie')
			)
		}),
		density: read(theme ?? input, 'density', oneOf(...choices.density)),
		composition: section({
			post: read(composition, 'post', oneOf('open', 'card', 'dossier', 'log')),
			portrait: read(composition, 'portrait', oneOf('gutter', 'inline', 'none')),
			names: read(composition, 'names', oneOf('plain', 'plate')),
			plate: read(composition, 'plate', oneOf('ink', 'accent'))
		}),
		imagery: section({
			placement: read(imagery, 'placement', oneOf('continuous', 'backdrop', 'header')),
			title: read(imagery, 'title', oneOf('page', 'art', 'hidden')),
			titleBacking: read(imagery, 'titleBacking', oneOf('shade', 'halo', 'none')),
			focus: focus && [focus[0], focus[1]],
			dominant: read(imagery, 'dominant', colour),
			range: range && [range[0], range[1]],
			treatments: section({
				veil: read(treatments, 'veil', percent),
				vignette: read(treatments, 'vignette', percent),
				duotone: read(treatments, 'duotone', percent),
				blur: read(treatments, 'blur', percent),
				parallax: read(treatments, 'parallax', percent)
			})
		}),
		chrome: section({ tint: read(source.group(input, 'chrome'), 'tint', integer(0, 8)) })
	};

	return source.valid ? record : undefined;
}

function roleColours(values: Record<string, Hex> | undefined): defs.ThemeRoles | undefined {
	if (!values) return;
	const result: defs.ThemeRoles = {};

	for (const [key, role] of Object.entries(roles)) {
		const value = values[role];

		if (value) result[key] = value;
	}

	return result;
}

function vector(value?: Ornament): defs.ThemeVector | undefined {
	if (!value) return;

	return {
		vb: value.vb,
		p: value.p.map(({ d, s, m, rule }) => ({
			d,
			m,
			stroke: s === undefined ? undefined : Math.round(s * 100),
			rule: rule === 'evenodd' ? rule : undefined
		}))
	};
}

/** Only repackage the allowlisted record. Never spread a frame message or the previous theme. */
export function editorTheme(input: Fields, preset: string): defs.Theme | undefined {
	const record = advancedRecord(input);

	if (!record) return;
	const { primary, secondary, mode, overrides, ...palette } = record.palette;
	const { display, reading, paragraphs, ...typography } = record.type ?? {};
	const { corner, ...corners } = record.shape ?? {};
	const { finish, ...material } = record.material ?? {};
	const { set, custom, ...ornament } = record.ornament ?? {};
	const { density, icons, motion, composition, imagery, chrome } = record;

	return {
		preset,
		primary,
		secondary,
		mode,
		display,
		reading,
		paragraphs,
		density,
		corner,
		finish,
		ornament: set,
		advanced: {
			palette: section({
				...palette,
				overrides: section({
					light: roleColours(overrides?.light),
					dark: roleColours(overrides?.dark)
				})
			}),
			material: section(material),
			// oxlint-disable-next-line anti-slop/no-shape-in-symbol-names -- World theme field.
			shape: section(corners),
			ornament: section({
				...ornament,
				custom: section({
					motif: vector(custom?.motif),
					corner: vector(custom?.corner),
					flank: vector(custom?.flank)
				})
			}),
			typography: section(typography),
			icons,
			motion,
			composition,
			imagery,
			chrome
		}
	};
}
