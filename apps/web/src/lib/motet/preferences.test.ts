import { describe, expect, it } from 'vitest';
import {
	DEFAULT_PREFERENCES,
	htmlAttributesFor,
	parsePreferencesCookie,
	serializePreferencesCookie,
	toCompileOptions,
	type StoredPreferences
} from './preferences.js';

describe('reader appearance preferences', () => {
	// Corrupted or attacker-crafted cookies must fall back to defaults instead
	// of injecting arbitrary data-theme attributes or throwing during SSR.
	it('falls back safely on missing, malformed, or out-of-range cookie values', () => {
		expect(parsePreferencesCookie(undefined)).toEqual(DEFAULT_PREFERENCES);
		expect(parsePreferencesCookie('%not-valid')).toEqual(DEFAULT_PREFERENCES);
		expect(
			parsePreferencesCookie(
				encodeURIComponent(
					JSON.stringify({
						theme: '"><script>alert(1)</script>',
						readingFont: '"><img src=x>',
						textSize: '1;display:none',
						highContrast: 'true',
						paragraphs: 'diagonal',
						density: 'giant',
						decoration: 'maybe',
						plain: 'yes'
					})
				)
			)
		).toEqual(DEFAULT_PREFERENCES);
	});

	// A mode/contrast split must not silently lower contrast on an existing browser.
	it.each(['light', 'dark'])('preserves a pinned high-contrast %s cookie', (mode) => {
		const restored = parsePreferencesCookie(
			JSON.stringify({ theme: `contrast-${mode}`, focus: true })
		);

		expect(htmlAttributesFor(restored)).toContain(`data-theme="contrast-${mode}"`);
		expect(toCompileOptions(restored)).toMatchObject({
			mode,
			contrast: 'high',
			reader: { focus: true }
		});
	});

	// Invalid scale values should not hide prose or erase unrelated reader choices.
	it.each([-1, 0, 84, 99.5, 151, 900])('ignores a scale outside the slider: %s', (size) => {
		const restored = parsePreferencesCookie(
			JSON.stringify({ textSize: size, theme: 'world', highContrast: true })
		);

		expect(htmlAttributesFor(restored)).not.toContain('style=');
		expect(toCompileOptions(restored)).toMatchObject({
			mode: 'world',
			contrast: 'high',
			reader: { textScale: 1 }
		});
	});

	// Persisted reader settings must round-trip through the cookie and emit the
	// exact root HTML attributes needed for zero-FOUC first paint.
	it('round-trips persisted preferences and maps them to SSR html attributes and compile options', () => {
		const saved: StoredPreferences = {
			theme: 'dark',
			highContrast: true,
			readingFont: 'sans',
			textSize: 125,
			plain: false,
			decoration: 'off',
			plainDisplay: true,
			paragraphs: 'spaced',
			density: 'comfortable',
			reduceMotion: true,
			reduceTransparency: true,
			hideCounts: true,
			focus: true
		};

		const restored = parsePreferencesCookie(serializePreferencesCookie(saved));
		expect(restored).toEqual(saved);

		const attrs = htmlAttributesFor(restored);
		expect(attrs).toContain('data-theme="contrast-dark"');
		expect(attrs).toContain('data-reading-font="sans"');
		expect(attrs).toContain('--text-scale:1.25');
		expect(attrs).toContain('data-reduce-motion=""');
		expect(attrs).toContain('data-reduce-transparency=""');
		expect(attrs).toContain('data-hide-counts="on"');
		expect(attrs).toContain('data-focus="on"');
		expect(htmlAttributesFor(DEFAULT_PREFERENCES)).toBe('');

		const compiled = toCompileOptions(restored);
		expect(compiled.mode).toBe('dark');
		expect(compiled.contrast).toBe('high');
		expect(compiled.reader?.readingFont).toBe('sans');
		expect(compiled.reader?.textScale).toBe(1.25);
		expect(compiled.reader?.plainDisplay).toBe(true);
		expect(compiled.reader?.paragraphs).toBe('spaced');
		expect(compiled.reader?.hideCounts).toBe(true);
		expect(compiled.reader?.focus).toBe(true);
	});
});
