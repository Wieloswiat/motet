import type { at_motet_pilot_dicedefs } from '@motet/lexicons';

export type RollRequest = at_motet_pilot_dicedefs.Request;

export type RollResult = at_motet_pilot_dicedefs.Result;

function integer(n: number | undefined, min: number, max: number): n is number {
	return n !== undefined && Number.isInteger(n) && n >= min && n <= max;
}

// Snapshot the three inputs. Draft edits must never mutate a pending operation.
export function rollRequest(value: Partial<RollRequest>): RollRequest | null {
	if (!value || Object.keys(value).length !== 3) return null;

	const { count, sides, modifier } = value;

	if (!integer(count, 1, 20) || !integer(sides, 2, 1000) || !integer(modifier, -1000, 1000))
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

export function notation({ count, sides, modifier }: RollRequest): string {
	const suffix = modifier > 0 ? `+${modifier}` : modifier || '';

	return `${count}d${sides}${suffix}`;
}
