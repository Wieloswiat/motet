import { expect, it } from 'vitest';
import { audit, compileWorld } from '@motet/design/engine';
import { DEFAULT_PREFERENCES } from './preferences.js';
import { themeRecord, worldSheet } from './theme.js';
import { forWorld, readWorldReaders } from './theme-reader.js';

// Blindly spreading unknown lexicon fields would pass art URLs, CSS and even
// property names inherited from Object.prototype through to the first paint.
it('accepts only named treatments and six-digit colours from a projection', () => {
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
