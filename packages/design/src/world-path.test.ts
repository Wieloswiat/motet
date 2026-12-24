import fc from 'fast-check';
import { expect, it } from 'vitest';
import { pathData } from './world-path.js';

const settings: Pick<fc.Parameters, 'numRuns' | 'seed' | 'path'> = { numRuns: 500 };

if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;

// A number scan reads the flags and x as one oversized coordinate, rejecting valid imports.
it('accepts packed arc flags without relaxing the limit on the next coordinate', () => {
	const flag = fc.constantFrom(0, 1);
	const x = fc.integer({ min: 0, max: 1_000_000 });

	fc.assert(
		fc.property(fc.constantFrom('A', 'a'), flag, flag, x, (arc, large, sweep, end) => {
			const start = `M0 0${arc}2 3 0 `;

			expect(pathData(`${start}${large} ${sweep} ${end} 1`)).toBe(true);
			expect(pathData(`${start}${large}${sweep}${end} 1`)).toBe(true);
			expect(pathData(`${start}${large}${sweep}${end + 1_000_001} 1`)).toBe(false);
		}),
		settings
	);
});

// The engine accepts a path alphabet. That alone cannot tell whether the host will save it.
it('requires complete commands, nonnegative arc radii and single-bit flags', () => {
	for (const path of [
		['M0 0'],
		'L1 2',
		'M0 0L1',
		'M0 0z1 2',
		'M0 0, L1 2',
		'M0 0a-2 3 0 01 1 1',
		'M0 0a2 -3 0 01 1 1',
		'M0 0a2 3 0 21 1 1',
		'M0 0a2 3 0 02 1 1',
		'M0 0a2 3 0 0 ,1 1 1',
		'M0 0a2 3 0 01 ,1 1',
		'M0 0a2 3 0 01 1 1 2 3 0 01 1',
		'M0 0H-1.1e6',
		'M0 0H1e999',
		'M0 0\n',
		"M0 0'/>"
	]) {
		expect(pathData(path), String(path)).toBe(false);
	}
});

// An implicit repeat has no command letter to count toward the budget.
it('counts every character, even in repeated and packed segments', () => {
	const full = 'm0 0h1' + '-1'.repeat(1997);

	expect(pathData(full)).toBe(true);
	expect(pathData(full + 'z')).toBe(false);
	expect(pathData('M-1e6,1e6 A2 3 0 011000000 4 2 3 0 10.1-.2z')).toBe(true);
});
