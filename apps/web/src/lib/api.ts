import { page } from '$app/state';
import {
	at_motet_pilot_getlore as lore,
	at_motet_pilot_getpubliccharacter as character,
	at_motet_pilot_getpublicprofile as profile,
	at_motet_pilot_getscene as scene,
	at_motet_pilot_getworld as world,
	at_motet_pilot_listscenes as scenes,
	at_motet_pilot_listworldcharacters as characters,
	at_motet_pilot_search as find,
	at_motet_pilot_searchworlds as worlds
} from '@motet/lexicons';

export class XrpcError extends Error {
	constructor(
		public readonly status: number,
		public readonly error: string,
		message: string
	) {
		super(message);
		this.name = 'XrpcError';
	}
}

async function responseBody<Output>(response: Response): Promise<Output> {
	if (!response.ok) {
		let body: { error?: string; message?: string } | null = null;

		try {
			body = await response.json();
		} catch {
			// A proxy may return an error page instead of an XRPC error.
		}

		throw new XrpcError(
			response.status,
			body?.error ?? 'RequestFailed',
			body?.message ?? `AppView request failed (${response.status})`
		);
	}

	// Output is the generated type for the endpoint supplied by the caller.
	const body: Output = await response.json();

	return body;
}

// Sign out everywhere can leave a revoked cookie for saved-account recovery.
// These projections ignore the caller. Never retry a refused query as a guest.
const publicQueries = new Set<string>([
	lore.GetLoreNsid,
	character.GetPublicCharacterNsid,
	profile.GetPublicProfileNsid,
	scene.GetSceneNsid,
	world.GetWorldNsid,
	scenes.ListScenesNsid,
	characters.ListWorldCharactersNsid,
	find.SearchNsid,
	worlds.SearchWorldsNsid
]);

export async function query<Output>(
	fetcher: typeof fetch,
	method: string,
	params: Record<string, string | number | boolean | undefined> = {}
): Promise<Output> {
	const search = new URLSearchParams();

	for (const [name, value] of Object.entries(params)) {
		if (value !== undefined) search.set(name, String(value));
	}

	const suffix = search.size === 0 ? '' : `?${search}`;

	const response = await fetcher(`/xrpc/${method}${suffix}`, {
		headers: { accept: 'application/json' },
		...(publicQueries.has(method) && {
			credentials: 'omit',
			cache: 'no-store',
			redirect: 'error'
		})
	});

	return responseBody<Output>(response);
}

// A different tab can switch the shared cookie while this page still belongs to the old player.
export function accountHeaders(actor?: string): Record<string, string> {
	const account = actor ?? (import.meta.env.SSR ? undefined : page.data.session?.did);

	return account ? { 'X-Motet-Account': account } : {};
}

export async function procedure<Input, Output>(
	method: string,
	input: Input,
	signal?: AbortSignal,
	actor?: string
): Promise<Output> {
	const response = await fetch(`/xrpc/${method}`, {
		method: 'POST',
		referrerPolicy: 'origin',
		cache: 'no-store',
		mode: 'same-origin',
		redirect: 'error',
		signal,
		headers: {
			...accountHeaders(actor),
			'content-type': 'application/json',
			accept: 'application/json'
		},
		body: JSON.stringify(input)
	});

	return responseBody<Output>(response);
}
