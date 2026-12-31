import type { at_motet_pilot_dicedefs } from '@motet/lexicons';

export type RollRequest = at_motet_pilot_dicedefs.Request;

export type RollResult = at_motet_pilot_dicedefs.Result;

const modifierLimit = 1000;

export const rollHelp = 'Use whole numbers: 1–20 dice, 2–1000 sides, modifier −1000 to +1000.';

function integer(n: number | undefined, min: number, max: number): n is number {
	return n !== undefined && Number.isInteger(n) && n >= min && n <= max;
}

// Snapshot the three inputs. Draft edits must never mutate a pending operation.
export function rollRequest(value: Partial<RollRequest>): RollRequest | null {
	if (!value || Object.keys(value).length !== 3) return null;

	const { count, sides, modifier } = value;

	if (
		!integer(count, 1, 20) ||
		!integer(sides, 2, 1000) ||
		!integer(modifier, -modifierLimit, modifierLimit)
	)
		return null;

	return { count, sides, modifier };
}

/** Only pass a World admission result here, never a roll from the author's record. */
export function decodeRoll(value: Partial<RollResult>): RollResult | null {
	if (!value || Object.keys(value).length !== 5) return null;

	const { count, sides, modifier, faces, total } = value;
	const request = rollRequest({ count, sides, modifier });

	if (!request || !Array.isArray(faces) || faces.length !== request.count) return null;

	let sum = request.modifier;

	for (const face of faces) {
		if (!integer(face, 1, request.sides)) return null;
		sum += face;
	}

	if (total !== sum) return null;

	return { ...request, faces, total };
}

export const notationLimit = 128;

function diceTerm(text: string) {
	const match = /^(\d*)[dD](\d+|%)$/.exec(text);

	if (!match) return null;
	const count = match[1] === '' ? 1 : Number(match[1]);
	const sides = match[2] === '%' ? 100 : Number(match[2]);

	return rollRequest({ count, sides, modifier: 0 });
}

// A post carries one group of like dice. Reject anything that would change
// the possible faces or require keeping the expression to interpret the roll.
export function parseNotation(text: string): RollRequest | null {
	if (text.length > notationLimit) return null;
	const [first, ...terms] = text.trim().split(/(?=[+-])/);
	const roll = diceTerm(first.trim());

	if (!roll) return null;

	for (const term of terms) {
		const operand = term.slice(1).trim();

		if (/^\d+$/.test(operand)) {
			const amount = Number(operand);

			if (amount > modifierLimit) return null;
			roll.modifier += term[0] === '+' ? amount : -amount;

			if (Math.abs(roll.modifier) > modifierLimit) return null;
		} else {
			const extra = diceTerm(operand);

			if (term[0] !== '+' || !extra || extra.sides !== roll.sides) return null;
			roll.count += extra.count;
		}
	}

	return rollRequest(roll);
}

export function notation({ count, sides, modifier }: RollRequest): string {
	const suffix = modifier > 0 ? `+${modifier}` : modifier || '';

	return `${count}d${sides}${suffix}`;
}
