import fc from 'fast-check';
import { expect, it } from 'vitest';
import { audit, compileWorld } from '@motet/design/engine';
import { DEFAULT_PREFERENCES } from './preferences.js';
import { chooseTheme, createWorldSheet, recordTheme, starts, themeRecord } from './theme.js';
import { forWorld, readWorldReaders } from './theme-reader.js';

// Blindly spreading unknown lexicon fields would pass art URLs, CSS and even
// property names inherited from Object.prototype through to the first paint.
it('accepts only named treatments and six-digit colours from a projection', () => {
	const worldSheet = createWorldSheet();
	const injection = '</style><script>window.bad=true</script>';

	const bad = {
		preset: 'constructor',
		primary: `#123456;${injection}`,
		secondary: 'inherit',
		display: '__proto__',
		ornament: injection,
		mode: injection,
		imagery: { art: 'https://example.test/track' },
		palette: { overrides: { dark: { ink: '#efefef' } } }
	};

	expect(worldSheet(bad, DEFAULT_PREFERENCES)).toEqual(
		worldSheet({ preset: 'motet' }, DEFAULT_PREFERENCES)
	);
});

// A reader's local mode must not replace the rest of their accessibility settings.
it('switches just one World to dark while keeping global plain and high contrast', () => {
	const worldSheet = createWorldSheet();

	const [local] = readWorldReaders(
		encodeURIComponent(
			JSON.stringify([
				{ did: 'did:plc:a', mode: 'dark', plain: false, highContrast: false, decoration: 'on' }
			])
		)
	);

	const preferred = forWorld({ ...DEFAULT_PREFERENCES, plain: true, highContrast: true }, local!);
	const actual = worldSheet({ preset: 'vellum', mode: 'light', display: 'cormorant' }, preferred);

	expect(actual).toEqual(
		worldSheet(undefined, {
			...DEFAULT_PREFERENCES,
			theme: 'dark',
			plain: true,
			highContrast: true
		})
	);
});

// A cache keyed on the preset or World alone would hide nested edits or a reader change on navigation.
it('gives a returning reader the same World appearance as a fresh visit after each change', () => {
	const visit = createWorldSheet();
	const theme = { preset: 'hollow', advanced: { typography: { tracking: 20 } } };
	const reader = { ...DEFAULT_PREFERENCES };

	visit(theme, reader);
	theme.advanced.typography.tracking = 40;
	expect(visit(theme, reader)).toEqual(createWorldSheet()(theme, reader));
	reader.textSize = 125;
	expect(visit(theme, reader)).toEqual(createWorldSheet()(theme, reader));
	reader.highContrast = true;
	expect(visit(theme, reader)).toEqual(createWorldSheet()(theme, reader));
	const local = forWorld(reader, { plain: true, mode: 'dark' });
	expect(visit(theme, local)).toEqual(createWorldSheet()(undefined, local));
});

// A very light custom seed cannot become the literal fill behind white text.
it('keeps accent labels legible for extreme authored colours', () => {
	const record = themeRecord({ preset: 'vellum', primary: '#ffffff', secondary: '#000000' });

	for (const mode of ['light', 'dark'] as const) {
		const { palette } = compileWorld(record, { mode, contrast: 'high' });

		expect(
			audit(palette).find((check) => check.role === 'on-accent')?.ratio
		).toBeGreaterThanOrEqual(7);
	}
});

// A preset's special profile, level or drop cap must survive opening the Creator and applying without edits.
it('keeps existing Worlds looking the same in both modes after an editor round trip', () => {
	for (const preset of starts) {
		for (const before of [
			themeRecord({ preset }),
			themeRecord({ preset, corner: 'round', ornament: 'none' })
		]) {
			const theme = recordTheme(before, preset);

			expect(theme).toBeDefined();
			const after = themeRecord(JSON.parse(JSON.stringify(theme)));

			for (const mode of ['light', 'dark'] as const) {
				expect(compileWorld(after, { mode })).toEqual(compileWorld(before, { mode }));
			}
		}
	}
});

// Treating a full record as a preset patch could put back a cleared seed, mode or depth.
// A truthy check could silently drop zeroes and stroke rounding could move a fine line.
it('preserves authored settings and cleared fields, but not editor metadata, through JSON', () => {
	const settings: Pick<fc.Parameters, 'seed' | 'path'> = {};

	if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

	if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;

	fc.assert(
		fc.property(
			fc.integer({ min: 1, max: 800 }),
			fc.integer({ min: -40, max: 160 }),
			fc.integer({ min: 0, max: 200 }),
			fc.boolean(),
			(stroke, tracking, chroma, dropCap) => {
				const vector = {
					vb: [32, 24],
					p: [{ d: 'M0 6a2 2 0 0110 0L1.5-2z', s: stroke / 100, m: true }]
				};

				const draft = {
					palette: {
						primary: '#123456',
						chroma,
						overrides: { light: { 'ink-muted': '#446688' }, dark: { 'surface-raised': '#010203' } }
					},
					ornament: { set: 'fade', level: 2, dropCap, custom: { motif: vector } },
					type: { tracking, reading: 'sans' },
					composition: { post: 'log', portrait: 'none', names: 'plate', plate: 'accent' },
					imagery: {
						focus: [0, 100],
						treatments: { parallax: 0, duotone: 100 },
						range: ['#000000', '#ffffff']
					}
				};

				const theme = recordTheme(
					{ ...draft, id: 'local-only', name: 'local-only', sample: 'local-only' },
					'kepler'
				);

				expect(theme?.advanced?.ornament?.custom?.motif?.p[0]?.stroke).toBe(stroke);
				expect(theme?.advanced?.palette?.overrides?.light?.inkMuted).toBe('#446688');
				const json = JSON.stringify(theme);

				expect(json).not.toContain('local-only');
				expect(themeRecord(JSON.parse(json))).toEqual({ name: 'World', ...draft });
			}
		),
		settings
	);
});

// A stale scale of zero makes rounded corners square. A custom vector takes precedence over a named set.
it('replaces conflicting settings on a quick change without mutating history', () => {
	const saved = recordTheme(
		{
			...themeRecord({ preset: 'ashfall' }),
			ornament: {
				set: 'rule',
				level: 2,
				edge: 'arch',
				dropCap: true,
				custom: { motif: { vb: [22, 8], p: [{ d: 'M1 2L8 4' }] } }
			}
		},
		'ashfall'
	);

	expect(saved).toBeDefined();
	const rounded = chooseTheme(saved, 'corner', 'round');
	const changed = chooseTheme(rounded, 'ornament', 'none');
	const preview = compileWorld(themeRecord(changed));

	expect(preview.vars['radius-lg']).not.toBe('0px');
	expect(preview.vars['orn-motif']).toBe('none');
	expect(changed.advanced?.ornament).toEqual({ edge: 'arch', dropCap: true, level: 0 });
	expect(compileWorld(themeRecord(saved)).vars['orn-motif']).toContain('M1 2L8 4');
});

// path.d, stroke and fill rule all enter a CSS data URL. The public projection must be
// checked independently of the editor, including malformed path commands and fixed limits.
it('refuses invalid vectors in drafts and never renders them from projections', () => {
	const worldSheet = createWorldSheet();
	const injected = `M0 0' /></svg></style><script>`;
	const palette = { primary: '#123456' };
	const fallback = worldSheet({ preset: 'motet', ...palette }, DEFAULT_PREFERENCES);

	for (const path of [
		{ d: injected },
		{ d: 'M0 0', rule: injected },
		{ d: 'M0 0', m: injected },
		{ d: 'M0 0a2 3 0 2 0 1 1' },
		{ d: 'M0 0a2 3 0 1 ,0 1 1' },
		{ d: 'M0 0z1 2' },
		{ d: 'M0 0L1' },
		{ d: 'M0 0, L1 2' },
		{ d: 'M1e7 1' },
		{ d: 'M1 2\n' },
		{ d: 'M0 0' + 'h1'.repeat(2000) }
	]) {
		const custom = { motif: { vb: [32, 12], p: [path] } };
		const ornament = { level: 1, custom };

		expect(recordTheme({ palette, ornament })).toBeUndefined();
		expect(
			worldSheet(
				JSON.parse(JSON.stringify({ preset: 'motet', ...palette, advanced: { ornament } })),
				DEFAULT_PREFERENCES
			)
		).toEqual(fallback);
	}
});

// The engine mirrors paths and repeats a corner four times. A separate cap per slot
// would let a single theme substantially exceed the page's ornament budget.
it('limits path bytes across all slots, not just each individual ornament', () => {
	const palette = { primary: '#123456' };
	const full = { d: 'M0 0' + 'h1'.repeat(1998) };
	const motif = { vb: [32, 12], p: [full] };
	const custom = { motif, corner: motif, flank: motif };

	expect(recordTheme({ palette, ornament: { custom } })).toBeDefined();
	const extra = { ...custom, corner: { ...motif, p: [full, { d: 'M0 0' }] } };

	expect(recordTheme({ palette, ornament: { custom: extra } })).toBeUndefined();
});

// Malformed values must not coerce to numbers or reach the compiler's ordinary object lookups.
it('prevents bad messages from replacing a draft or adding image URLs', () => {
	const palette = { primary: '#123456' };
	const worldSheet = createWorldSheet();
	const art = 'https://example.test/track';

	for (const invalid of [
		{ imagery: { art } },
		{ type: { display: 'constructor' } },
		{ motion: { character: '__proto__' } },
		{ material: { grain: '3' } },
		{ type: { weight: Infinity } },
		{ chrome: { tint: 8.1 } },
		{ imagery: { focus: [100, 101] } },
		{ palette: { ...palette, overrides: { dark: { ink: 'var(--accent)' } } } }
	]) {
		expect(recordTheme({ palette, ...invalid })).toBeUndefined();
	}

	const theme = {
		preset: 'hollow',
		advanced: { imagery: { art }, motion: { character: '__proto__' } }
	};

	expect(worldSheet(theme, DEFAULT_PREFERENCES)).toEqual(
		worldSheet({ preset: 'hollow' }, DEFAULT_PREFERENCES)
	);
});
