import { expect, it } from 'vitest';
import fc from 'fast-check';
import { cursorBefore, parsePlace } from './reading.js';

// A getScene cursor is exclusive. Subtracting from seq alone drops the
// first post after a World recovery or wraps back to the first page.
it('starts exactly at the linked place across epochs, including sequence zero', () => {
	const component = fc.oneof(fc.constant(0), fc.integer({ min: 0, max: Number.MAX_SAFE_INTEGER }));

	fc.assert(
		fc.property(component, component, (epoch, seq) => {
			const cursor = cursorBefore(parsePlace(`${epoch}:${seq}`));
			const rank = (BigInt(epoch) << 63n) + BigInt(seq);

			if (cursor === undefined) {
				expect(rank).toBe(0n);

				return;
			}

			const [beforeEpoch, beforeSeq] = cursor.split(':').map(BigInt);
			expect(beforeSeq).toBeGreaterThanOrEqual(0n);
			expect(beforeSeq).toBeLessThan(1n << 63n);
			expect((beforeEpoch << 63n) + beforeSeq).toBe(rank - 1n);
		})
	);
});
