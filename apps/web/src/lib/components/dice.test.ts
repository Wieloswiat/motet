import fc from 'fast-check';
import { expect, it } from 'vitest';
import { notation, parseNotation } from './dice.js';

// A per-die modifier or a dropped group would change the request when a
// player spells the same roll as a sum instead of a single group.
it('preserves every face and applies the modifier once, even for custom dice', () => {
	fc.assert(
		fc.property(
			fc.record({
				count: fc.integer({ min: 1, max: 20 }),
				sides: fc.integer({ min: 2, max: 1000 }),
				modifier: fc.integer({ min: -1000, max: 1000 })
			}),
			(roll) => {
				const split = `d${roll.sides}+`.repeat(roll.count - 1) + `d${roll.sides}`;
				const suffix = roll.modifier < 0 ? `${roll.modifier}` : `+${roll.modifier}`;
				expect(parseNotation(split + suffix)).toEqual(roll);
				expect(parseNotation(notation(roll))).toEqual(roll);
			}
		)
	);
});

it('adds like dice across modifiers without treating d% as a percentage of the total', () => {
	expect(parseNotation(' D% - 1 + 2d100 + 3 ')).toEqual({ count: 3, sides: 100, modifier: 2 });
	expect(parseNotation('19d1000 + d1000 - 1000')).toEqual({
		count: 20,
		sides: 1000,
		modifier: -1000
	});
});

// Accepting a valid prefix, rounding or cancelling oversized terms could
// silently replace a roll with one the player did not choose.
it('rejects unsupported operations and over-limit groups, terms and partial sums', () => {
	for (const text of [
		'',
		'42',
		'd',
		'd6d6',
		'd6+',
		'2d6 + -1',
		'd6 + 1\n2',
		'd6--1',
		'd6 + 1.5',
		'd6+1e2',
		'd6!',
		'2d20kh1',
		'd6 * 2',
		'd6 + d8',
		'd6 - d6',
		'd6 + 0d6',
		'21d6',
		'20d6 + d6',
		'd1',
		'd1001',
		'd6 - 1001',
		'd6 + 1000 + 1 - 1',
		'd6 - 1000 - 1 + 1',
		'd6 + 1 - 1001',
		`d6 + ${'9'.repeat(40)}`,
		`d6${'+1'.repeat(64)}`
	])
		expect(parseNotation(text), text).toBeNull();
});
