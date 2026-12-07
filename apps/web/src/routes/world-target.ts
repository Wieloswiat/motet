export type WorldTarget = { ok: true; actor: string } | { ok: false; message: string };

/** Normalize a World handle or DID entered on the home page before route navigation. */
export function parseWorldTarget(input: string): WorldTarget {
	const trimmed = input.trim();
	const actor = trimmed.startsWith('@') ? trimmed.slice(1) : trimmed;

	if (!actor) {
		return { ok: false, message: 'Enter a World handle or DID.' };
	}

	if (actor === '.' || actor === '..' || /[\s/?#\\]/.test(actor)) {
		return { ok: false, message: 'Enter a World handle or DID, not a URL or path.' };
	}

	return { ok: true, actor };
}
