import fc from 'fast-check';
import { expect, it } from 'vitest';
import { scheduled } from './draft.js';

// Today's offset can differ from the one on the scheduled day. A normalized
// daylight-saving gap must not silently become a different meeting time.
it('schedules the chosen wall time with an explicit offset or refuses it when the clock skips it', () => {
	fc.assert(
		fc.property(fc.integer({ min: 0, max: 366 * 1440 - 1 }), (minutes) => {
			const time = new Date(Date.UTC(2028, 0, 1, 0, minutes)).toISOString().slice(0, 16);
			const date = new Date(2028, 0, 1, 0, minutes);
			const start = scheduled(time);

			if (date.getHours() !== Math.floor(minutes / 60) % 24 || date.getMinutes() !== minutes % 60) {
				expect(start).toBeUndefined();
			} else {
				expect(start).toMatch(/[+-]\d{2}:\d{2}$/);
				expect(Date.parse(start ?? '')).toBe(date.getTime());
			}
		})
	);
});
