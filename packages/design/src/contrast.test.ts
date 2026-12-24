import { readFileSync } from 'node:fs';
import fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { contrast, themes } from './contrast.js';
import * as motet from './engine/motet.js';
import { globalCss } from './panda/global.js';

const css = readFileSync(new URL('./tokens.css', import.meta.url), 'utf8');

function compositeHex(topHexWithAlpha: string, underHex: string): string {
	const clean = topHexWithAlpha.replace('#', '');
	const under = underHex.replace('#', '');
	const alpha = clean.length === 8 ? Number.parseInt(clean.slice(6, 8), 16) / 255 : 1;
	const channels: number[] = [];

	for (let i = 0; i < 6; i += 2) {
		const top = Number.parseInt(clean.slice(i, i + 2), 16);
		const bg = Number.parseInt(under.slice(i, i + 2), 16);

		channels.push(Math.round(top * alpha + bg * (1 - alpha)));
	}

	return hex(channels);
}

const byte = fc.integer({ min: 0, max: 255 });
const rgb = fc.tuple(byte, byte, byte);

// Generate bytes, not arbitrary CSS: contrast accepts opaque #rrggbb colours.
function hex(channels: readonly number[]): motet.Hex {
	return `#${channels.map((channel) => channel.toString(16).padStart(2, '0')).join('')}`;
}

const colour = rgb.map(hex);

const propertySettings: Pick<fc.Parameters, 'numRuns' | 'seed' | 'path'> = { numRuns: 500 };

if (process.env.FC_SEED !== undefined) {
	propertySettings.seed = Number(process.env.FC_SEED);
}

if (process.env.FC_PATH !== undefined) {
	propertySettings.path = process.env.FC_PATH;
}

// Text on the surfaces it is set on, and labels on the fills they sit on.
const text: [string, string][] = [
	['ink', 'surface'],
	['ink', 'canvas'],
	['ink-muted', 'surface'],
	['ink-muted', 'surface-quiet'],
	['ink-muted', 'surface-overlay'],
	['accent-ink', 'surface'],
	['on-accent', 'accent'],
	['on-accent-soft', 'accent-soft'],
	['danger-ink', 'surface'],
	['danger-ink', 'danger-soft'],
	['on-danger', 'danger'],
	['caution-ink', 'surface'],
	['caution-ink', 'caution-soft'],
	['on-caution', 'caution'],
	['positive-ink', 'surface'],
	['positive-ink', 'positive-soft'],
	['on-positive', 'positive'],
	['info-ink', 'surface'],
	['info-ink', 'info-soft'],
	['on-info', 'info'],
	['chrome-ink', 'chrome-bg-solid'],
	['chrome-ink-muted', 'chrome-bg-solid'],
	['chrome-accent', 'chrome-bg-solid']
];

// Borders and focus rings that carry meaning: WCAG's 3:1 for UI components.
const graphics: [string, string][] = [
	['line-strong', 'surface'],
	['focus', 'surface']
];

// The theme checks are only as good as `contrast`, so it must give WCAG's
// ratios. WebAIM publishes these pairs to two decimals, truncated rather than
// rounded by Dec2: https://webaim.org/resources/contrastchecker/contrast.js?2
const reference: [string, string, number][] = [
	['#000000', '#ffffff', 21],
	['#0a0a0a', '#000000', 1.06],
	['#0b0b0b', '#000000', 1.06],
	['#767676', '#ffffff', 4.54],
	['#0000ff', '#ffffff', 8.59],
	['#ff0000', '#000000', 5.25]
];

describe('contrast', () => {
	it.each(reference)('%s and %s match the published %s:1 precision', (a, b, published) => {
		const ratio = contrast(a, b);

		expect(ratio).toBeGreaterThanOrEqual(published);
		expect(ratio).toBeLessThan(published + 0.01);
	});

	it.each([
		['#ff0000', 5.252],
		['#00ff00', 15.304],
		['#0000ff', 2.444]
	] as const)('%s has its WCAG primary luminance against black', (primary, ratio) => {
		// The sRGB primary luminances are fixed WCAG reference values, not
		// another implementation of the transfer curve under test.
		expect(contrast(primary, '#000000')).toBeCloseTo(ratio, 10);
	});

	it('uses the linear WCAG value at the last 8-bit step below the sRGB breakpoint', () => {
		// WCAG's linear endpoint gives the exact contrast 17473/16473 for byte
		// 10 against black. Two-decimal checker displays conceal a wrong branch.
		// https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html#dfn-relative-luminance
		expect(contrast('#0a0a0a', '#000000')).toBeCloseTo(17473 / 16473, 10);
	});

	it('does not change when foreground and background are exchanged', () => {
		fc.assert(
			fc.property(colour, colour, (foreground, background) => {
				expect(contrast(foreground, background)).toBe(contrast(background, foreground));
			}),
			propertySettings
		);
	});

	it('gives identical colours the minimum contrast of 1:1', () => {
		fc.assert(
			fc.property(colour, (value) => {
				expect(contrast(value, value)).toBe(1);
			}),
			propertySettings
		);
	});

	it('keeps relative luminance between black and white for every sRGB colour', () => {
		fc.assert(
			fc.property(colour, (value) => {
				// Against black, a luminance in [0, 1] must produce contrast in
				// [1, 21]. This checks the private luminance through its public use.
				expect(contrast(value, '#000000')).toBeGreaterThanOrEqual(1);
				expect(contrast(value, '#000000')).toBeLessThanOrEqual(21);
				expect(contrast(value, '#ffffff')).toBeGreaterThanOrEqual(1);
				expect(contrast(value, '#ffffff')).toBeLessThanOrEqual(21);
			}),
			propertySettings
		);
	});

	it('keeps every foreground/background pair within the WCAG contrast range', () => {
		fc.assert(
			fc.property(colour, colour, (foreground, background) => {
				const ratio = contrast(foreground, background);

				expect(ratio).toBeGreaterThanOrEqual(1);
				expect(ratio).toBeLessThanOrEqual(21);
			}),
			propertySettings
		);
	});

	it.each([
		['red', 0],
		['green', 1],
		['blue', 2]
	] as const)(
		'increasing %s alone increases luminance rather than reversing contrast',
		(_channelName, channelIndex) => {
			fc.assert(
				fc.property(rgb, fc.integer({ min: 0, max: 254 }), (channels, lowerValue) => {
					const lower = [...channels];
					const higher = [...channels];

					lower[channelIndex] = lowerValue;
					higher[channelIndex] = lowerValue + 1;

					expect(contrast(hex(higher), '#000000')).toBeGreaterThan(contrast(hex(lower), '#000000'));
					expect(contrast(hex(higher), '#ffffff')).toBeLessThan(contrast(hex(lower), '#ffffff'));
				}),
				propertySettings
			);
		}
	);
});

describe('theme extraction for accessibility checks', () => {
	const letter = fc.constantFrom(...'abcdefghijklmnopqrstuvwxyz');

	const themeName = fc
		.array(fc.oneof(letter, fc.constant('-')), { minLength: 1, maxLength: 20 })
		.map((characters) => characters.join(''));

	const roleName = fc
		.tuple(letter, fc.array(fc.oneof(letter, fc.constantFrom(...'0123456789-')), { maxLength: 20 }))
		.map(([first, rest]) => first + rest.join(''));

	const handoff = fc.uniqueArray(
		fc.record({
			name: themeName,
			colours: fc.dictionary(roleName, colour, { minKeys: 1, maxKeys: 8 })
		}),
		{ minLength: 2, maxLength: 5, selector: (theme) => theme.name }
	);

	it('keeps every theme and opaque role without leaking neighbouring selectors or alpha colours', () => {
		fc.assert(
			fc.property(
				handoff,
				fc.boolean(),
				fc.constantFrom('', ' ', '\t', '\n'),
				(expected, rootAlias, gap) => {
					const blocks = expected.map(({ name, colours }, index) => {
						const selector = `${rootAlias && index === 0 ? ':root, ' : ''}[data-theme="${name}"]`;

						const declarations = Object.entries(colours)
							.map(([role, value]) => `  --${role}:${gap}${value};`)
							.join('\n');

						return `${selector}${gap}{\n${declarations}\n  --scrim: #01234567;\n  --overlay: rgb(0 0 0 / 0.5);\n}`;
					});

					const stylesheet = [
						':root { --outside: #fedcba; }',
						...blocks,
						'.world [data-theme="unrelated"] { --outside: #abcdef; }'
					].join('\n');

					expect(themes(stylesheet)).toEqual(expected);
				}
			),
			propertySettings
		);
	});

	it('retains an empty theme so missing accessibility roles cannot disappear silently', () => {
		expect(themes('[data-theme="dark"]{}')).toEqual([{ name: 'dark', colours: {} }]);
	});

	it('keeps the last opaque declaration, matching the CSS cascade', () => {
		expect(
			themes('[data-theme="light"] { --ink: #ffffff; --ink: #000000; --surface: #fefefe; }')
		).toEqual([{ name: 'light', colours: { ink: '#000000', surface: '#fefefe' } }]);
	});

	it('does not treat shortened, alpha, or suffixed hexadecimal values as opaque colours', () => {
		expect(
			themes(`[data-theme="light"] {
  --short: #abc;
  --alpha: #11223344;
  --hex-suffix: #abcdefa;
  --word-suffix: #abcdefg;
  --alias: var(--ink);
  --opaque: #123456;
}`)
		).toEqual([{ name: 'light', colours: { opaque: '#123456' } }]);
	});

	it('does not turn an incomplete or unrelated selector into a named theme', () => {
		expect(
			themes(`:root { --ink: #000000; }
[data-theme=""] { --ink: #000000; }
[data-theme="light"]:focus { --ink: #000000; }
[data-theme="unfinished" { --ink: #000000; }
[data-theme="unclosed"] { --ink: #000000;`)
		).toEqual([]);
	});
});

describe('tokens.css', () => {
	describe.each([
		['light', 4.5],
		['dark', 4.5],
		['contrast-light', 7],
		['contrast-dark', 7]
	] as const)('%s', (name, minimum) => {
		it.each(text)(`%s on %s reaches ${minimum}:1`, (fg, bg) => {
			const theme = themes(css).find((candidate) => candidate.name === name);

			expect(theme, `${name} theme`).toBeDefined();

			const colours = theme!.colours;

			expect(colours[fg], fg).toBeDefined();
			expect(colours[bg], bg).toBeDefined();
			expect(contrast(colours[fg]!, colours[bg]!)).toBeGreaterThanOrEqual(minimum);
		});

		it.each(graphics)('%s on %s reaches 3:1', (fg, bg) => {
			const theme = themes(css).find((candidate) => candidate.name === name);

			expect(theme, `${name} theme`).toBeDefined();

			const colours = theme!.colours;

			expect(colours[fg], fg).toBeDefined();
			expect(colours[bg], bg).toBeDefined();
			expect(contrast(colours[fg]!, colours[bg]!)).toBeGreaterThanOrEqual(3);
		});
	});
});

describe('World theme engine contrast guarantees', () => {
	// Every shipped preset must meet AA (standard) and AAA (high) on every role,
	// and audit() must enforce high-contrast targets rather than approving AA-only fills.
	it.each(Object.entries(motet.presets))(
		'preset %s passes standard and high contrast across light and dark modes',
		(_key, record) => {
			for (const mode of ['light', 'dark'] as const) {
				for (const level of ['standard', 'high'] as const) {
					const compiled = motet.compileWorld(record, {
						mode,
						contrast: level,
						// Simulate browsers with native corner and blur support.
						// oxlint-disable-next-line anti-slop/no-shape-in-symbol-names
						supports: { cornerShape: true, backdrop: true }
					});

					const textMin = level === 'high' ? 7 : 4.5;
					const results = motet.audit(compiled.palette);

					for (const check of results) {
						expect(check.pass, `${_key} ${mode}/${level} ${check.role}`).toBe(true);
					}

					const hexMap = compiled.palette.hex;

					expect(contrast(hexMap['on-accent']!, hexMap.accent!)).toBeGreaterThanOrEqual(textMin);
					expect(contrast(hexMap['danger-ink']!, hexMap['danger-soft']!)).toBeGreaterThanOrEqual(
						textMin
					);
					expect(contrast(hexMap['caution-ink']!, hexMap['caution-soft']!)).toBeGreaterThanOrEqual(
						textMin
					);
					expect(
						contrast(hexMap['positive-ink']!, hexMap['positive-soft']!)
					).toBeGreaterThanOrEqual(textMin);
					expect(contrast(hexMap['info-ink']!, hexMap['info-soft']!)).toBeGreaterThanOrEqual(
						textMin
					);

					// If feature detection falls back to solid chrome, this test no longer checks blending.
					expect(Number.parseFloat(compiled.vars['chrome-blur'] ?? '')).toBeGreaterThan(0);

					for (const backdrop of ['#000000', '#ffffff']) {
						const chromeUnder = compositeHex(compiled.vars['chrome-bg']!, backdrop);

						expect(contrast(compiled.vars['chrome-ink']!, chromeUnder)).toBeGreaterThanOrEqual(
							textMin
						);
						expect(
							contrast(compiled.vars['chrome-ink-muted']!, chromeUnder)
						).toBeGreaterThanOrEqual(textMin);
						expect(contrast(compiled.vars['chrome-accent']!, chromeUnder)).toBeGreaterThanOrEqual(
							textMin
						);
					}
				}
			}
		}
	);

	// At positive depth, solving only the foreground can leave even white text below 15:1.
	it('keeps high-contrast text readable on generated raised surfaces and overlays', () => {
		for (const dark of [1, 2] as const) {
			const { hex } = motet.buildPalette(
				{ name: 'Depth', palette: { primary: '#123456', depth: { dark } } },
				'dark',
				{ contrast: 'high' }
			);

			for (const role of ['surface-raised', 'surface-overlay']) {
				expect(contrast(hex.ink!, hex[role]!)).toBeGreaterThanOrEqual(15);
			}
		}
	});

	// Page ink can pass every surface check yet disappear on a custom selection fill.
	it('keeps selected text readable when the author changes both ink and the soft accent', () => {
		const selection = globalCss['::selection'];

		for (const mode of ['light', 'dark'] as const) {
			const overrides = { [mode]: { ink: '#808080', 'accent-soft': '#888888' } } as const;

			for (const level of ['standard', 'high'] as const) {
				const { vars } = motet.compileWorld(
					{ name: 'Selection', palette: { primary: '#123456', overrides } },
					{ mode, contrast: level }
				);

				const resolve = (value: string) => vars[value.slice('var(--'.length, -1)]!;

				expect(
					contrast(resolve(selection.color), resolve(selection.backgroundColor))
				).toBeGreaterThanOrEqual(level === 'high' ? 7 : 4.5);
			}
		}
	});

	// Authored overrides on grounds, soft fills, or accent must never collapse text contrast
	// below WCAG floors regardless of the chosen hex.
	it('keeps text and button contrast above WCAG floors under arbitrary surface and accent overrides', () => {
		fc.assert(
			fc.property(
				colour,
				colour,
				colour,
				fc.constantFrom<'light' | 'dark'>('light', 'dark'),
				fc.constantFrom<'standard' | 'high'>('standard', 'high'),
				(surfaceHex, accentHex, softHex, mode, level) => {
					const record: motet.WorldRecord = {
						...motet.defaultRecord,
						palette: {
							...motet.defaultRecord.palette,
							overrides: {
								[mode]: {
									surface: surfaceHex,
									accent: accentHex,
									'accent-soft': softHex
								}
							}
						}
					};

					const palette = motet.buildPalette(record, mode, { contrast: level });
					const textMin = level === 'high' ? 7 : 4.5;

					expect(contrast(palette.hex.ink!, palette.hex.surface!)).toBeGreaterThanOrEqual(textMin);
					expect(contrast(palette.hex['ink-muted']!, palette.hex.surface!)).toBeGreaterThanOrEqual(
						textMin
					);
					expect(contrast(palette.hex['on-accent']!, palette.hex.accent!)).toBeGreaterThanOrEqual(
						textMin
					);
					expect(
						contrast(palette.hex['on-accent-soft']!, palette.hex['accent-soft']!)
					).toBeGreaterThanOrEqual(textMin);
				}
			),
			{ ...propertySettings, numRuns: 60 }
		);
	});

	// The label may need to get lighter even on a light page. Solving it before the fill
	// also lets changing key order break contrast or cause an unnecessary adjustment.
	it('keeps authored labels readable against the final button fill in either override order', () => {
		for (const mode of ['light', 'dark'] as const) {
			for (const level of ['standard', 'high'] as const) {
				const compile = (values: Record<string, motet.Hex>) =>
					motet.buildPalette(
						{
							name: 'Button',
							palette: { primary: '#2b6b8a', overrides: { [mode]: values } }
						},
						mode,
						{ contrast: level }
					);

				const label = { 'on-accent': '#777777' } as const;
				const both = compile({ ...label, accent: '#777777' });

				expect(compile({ accent: '#777777', ...label })).toEqual(both);

				for (const palette of [compile(label), both]) {
					expect(contrast(palette.hex['on-accent']!, palette.hex.accent!)).toBeGreaterThanOrEqual(
						level === 'high' ? 7 : 4.5
					);
					expect(palette.adjustments.filter(({ role }) => role === 'on-accent')).toHaveLength(1);
				}

				const readable = mode === 'light' ? '#fffafa' : '#000011';

				expect(compile({ 'on-accent': readable }).hex['on-accent']).toBe(readable);
			}
		}
	});

	// Reader overrides for display typography, paragraph spacing, badge counts, and focus mode
	// must override World styling without stripping the World's colour palette.
	it('applies reader display, paragraph, count, and focus overrides while preserving World colours', () => {
		const record = motet.presets.neon;

		if (record === undefined) throw new Error('The neon preset is missing');

		const plainDisplay = motet.compileWorld(record, {
			mode: 'dark',
			reader: { plainDisplay: true, paragraphs: 'spaced', hideCounts: true, focus: true }
		});

		const baseline = motet.compileWorld(record, { mode: 'dark' });

		expect(plainDisplay.vars.accent).toBe(baseline.vars.accent);
		expect(plainDisplay.vars['font-display']).toBe('var(--font-ui)');
		expect(plainDisplay.vars['display-case']).toBe('none');
		expect(plainDisplay.vars['name-case']).toBe('none');
		expect(plainDisplay.attrs['data-paragraphs']).toBe('spaced');
		expect(plainDisplay.attrs['data-hide-counts']).toBe('on');
		expect(plainDisplay.attrs['data-focus']).toBe('on');
	});
});
