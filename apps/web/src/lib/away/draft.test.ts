import fc from 'fast-check';
import { expect, it } from 'vitest';
import { localDay, noteIssue, returnTime } from './draft.js';

// Editing a note in another time zone must not change the instant or extend an expired absence.
it('preserves exact return times only inside the allowed window', () => {
	const now = Date.parse('2027-01-01T04:15Z');
	const year = Date.parse('2028-01-01T04:15Z');

	fc.assert(
		fc.property(
			fc.oneof(
				fc.constantFrom(now, now + 1, year, year + 1),
				fc.integer({ min: now - 1_000_000, max: year + 1_000_000 })
			),
			(time) => {
				const instant = new Date(time).toISOString();
				expect(returnTime(localDay(instant), instant, now)).toBe(
					time > now && time <= year ? instant : null
				);
			}
		)
	);
});

// Parsing a date as UTC moves midnight for players elsewhere. Invalid dates must never mean “indefinite”.
it('starts a new return day at device-local midnight and rejects impossible dates', () => {
	const now = Date.UTC(2027, 0, 1);
	expect(returnTime('2027-06-02', undefined, now)).toBe(new Date(2027, 5, 2).toISOString());
	expect(returnTime('2027-02-29', undefined, now)).toBeNull();
	expect(returnTime('2027-12-32', undefined, now)).toBeNull();
	expect(returnTime('', '2027-06-02T10:00:00Z', now)).toBeUndefined();
});

// UTF-16 length rejects some short emoji notes but accepts over-limit combining marks.
it('accepts 300 complete graphemes and 1,200 bytes independently, but not one more', () => {
	expect(noteIssue('🪐'.repeat(300))).toBe('');
	expect(noteIssue('é'.repeat(301))).not.toBe('');
	expect(noteIssue('🪐'.repeat(299) + 'é́')).not.toBe('');
});
