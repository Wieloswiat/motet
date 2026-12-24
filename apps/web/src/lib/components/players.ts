export type Player = { did: string; handle: string };

const label = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i;

export function fullHandle(value: string): boolean {
	const parts = value.split('.');

	return (
		value.length <= 253 &&
		parts.length > 1 &&
		parts.every((part) => label.test(part)) &&
		/^[a-z]/i.test(parts.at(-1) ?? '')
	);
}

export function playerDid(value: string): boolean {
	return (
		/^did:plc:[a-z2-7]{24}$/.test(value) ||
		(value.startsWith('did:web:') && fullHandle(value.slice(8)))
	);
}

/** Never qualify a full handle, DID or independent provider URL. */
export function playerIdentifier(value: string, domain?: string | null): string {
	const name = value.trim().replace(/^@/, '');

	if (domain && label.test(name) && fullHandle(domain)) return `${name}.${domain}`;

	return name;
}

type Lookup =
	| { action: 'resolve' | 'suggest' | 'bluesky'; query: string }
	| { action: 'labels'; dids: string[] };

export async function players(actor: string, body: Lookup, signal: AbortSignal): Promise<Player[]> {
	const response = await fetch('/oauth/players', {
		method: 'POST',
		mode: 'same-origin',
		redirect: 'error',
		headers: { 'content-type': 'application/json', 'X-Motet-Account': actor },
		body: JSON.stringify(body),
		signal: AbortSignal.any([signal, AbortSignal.timeout(12_000)])
	});

	if (!response.ok) throw new Error('Account lookup failed');

	return response.json();
}

/** Roster and cast labels are hints. Keep actions available by DID during an outage. */
export async function playerLabels(
	actor: string,
	dids: string[],
	signal: AbortSignal
): Promise<Map<string, string>> {
	const unique = [...new Set(dids)].slice(0, 64);

	if (!unique.length) return new Map();

	try {
		const entries = await players(actor, { action: 'labels', dids: unique }, signal);

		return new Map(entries.map(({ did, handle }) => [did, handle]));
	} catch {
		return new Map();
	}
}
