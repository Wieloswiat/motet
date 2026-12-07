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
						paragraphs: 'diagonal',
						density: 'giant',
						decoration: 'maybe',
						plain: 'yes'
					})
				)
			)
		).toEqual(DEFAULT_PREFERENCES);
	});

	// Persisted reader settings must round-trip through the cookie and emit the
	// exact root HTML attributes needed for zero-FOUC first paint.
	it('round-trips persisted preferences and maps them to SSR html attributes and compile options', () => {
		const saved: StoredPreferences = {
			theme: 'contrast-dark',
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
		expect(attrs).toContain('data-reduce-motion=""');
		expect(attrs).toContain('data-reduce-transparency=""');
		expect(attrs).toContain('data-hide-counts="on"');
		expect(attrs).toContain('data-focus="on"');
		expect(htmlAttributesFor(DEFAULT_PREFERENCES)).toBe('');

		const compiled = toCompileOptions(restored);
		expect(compiled.mode).toBe('dark');
		expect(compiled.contrast).toBe('high');
		expect(compiled.reader?.plainDisplay).toBe(true);
		expect(compiled.reader?.paragraphs).toBe('spaced');
		expect(compiled.reader?.hideCounts).toBe(true);
		expect(compiled.reader?.focus).toBe(true);
	});
});
