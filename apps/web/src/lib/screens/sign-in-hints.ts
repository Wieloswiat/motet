import { fullHandle, playerIdentifier, type Player } from '#lib/components/players.js';
import { isString } from '#lib/text.js';

export type Source = 'motet' | 'bluesky';

export type Match = Player & { displayName?: string };

type Choice = { handle: string; displayName?: string; did?: string };

// Codes and app passwords can resemble short names. Skip automatic lookups,
// not explicit sign-in: the same spelling can be a real player’s handle.
export function handlePrefix(input: string): string {
	const prefix = input.replace(/^@/, '');

	if (!/^[a-z0-9][a-z0-9.-]{1,252}$/i.test(prefix)) return '';

	if (/^pds-[a-z2-7]{10}$/i.test(prefix) || /^[0-9]{8}$/.test(prefix)) return '';

	if (/^[a-z2-7]{5}-[a-z2-7]{5}$/i.test(prefix) || /^[a-z2-7]{24}$/i.test(prefix)) return '';

	if (/^(?:[a-z0-9]{4}-){3}[a-z0-9]{4}$/i.test(prefix) || /^eyJ.*\./.test(prefix)) return '';

	return prefix.toLowerCase();
}

/** Keep existing options in place when a match supplies a name for a completion. */
export function suggestions(prefix: string, domain: string | null, matches: Match[]): Choice[] {
	const choices = new Map<string, Choice>();

	for (const suffix of [domain, 'bsky.social']) {
		const handle = playerIdentifier(prefix, suffix).toLowerCase();

		if (handle !== prefix && fullHandle(handle)) choices.set(handle, { handle });
	}

	const seen = new Set<string>();

	for (const match of matches) {
		if (seen.has(match.did) || choices.get(match.handle)?.did) continue;
		seen.add(match.did);
		choices.set(match.handle, match);
	}

	return [...choices.values()];
}

export async function searchHandles(
	source: Source,
	query: string,
	signal: AbortSignal
): Promise<Match[]> {
	const response = await fetch('/oauth/sign-in-hints', {
		method: 'POST',
		credentials: 'omit',
		cache: 'no-store',
		mode: 'same-origin',
		redirect: 'error',
		referrerPolicy: 'origin',
		headers: { 'content-type': 'application/json' },
		body: JSON.stringify({ source, query }),
		signal: AbortSignal.any([signal, AbortSignal.timeout(12_000)])
	});

	if (!response.ok) throw new Error('Account search unavailable');
	const results: Match[] = await response.json();

	return results.slice(0, 6).flatMap(({ did, handle, displayName }) => {
		if (!isString(did) || !did || !isString(handle) || !fullHandle(handle)) return [];
		const name = handle.toLowerCase();

		if (name === 'handle.invalid') return [];

		return [
			{ did, handle: name, displayName: isString(displayName) ? displayName.trim() : undefined }
		];
	});
}
