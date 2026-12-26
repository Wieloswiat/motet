import { error } from '@sveltejs/kit';
import { at_motet_pilot_listworldcharacters as directory } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { storedWorldDid } from '#lib/motet/world-name.js';
import { cardMatches } from '../../../characters/card.js';
import { publicWorld } from '../world.server.js';

type Filters = { author?: string; q?: string; rkey?: string };

export async function directoryPage(
	request: Request,
	identifier: string,
	url: URL,
	filters: Filters | Promise<Filters>
) {
	const pendingWorld = publicWorld(request, identifier);
	const cursor = url.searchParams.get('cursor') ?? undefined;
	// DID links can start the directory read without waiting for the World header.
	const did = storedWorldDid(identifier) ? identifier : undefined;

	const listing = Promise.all([did ?? pendingWorld.then((world) => world.did), filters]).then(
		([world, query]) => characters(request, world, query, cursor)
	);

	const [world, page] = await Promise.all([pendingWorld, listing]);

	if (did && world.did !== did) error(502, 'Unexpected World from the AppView.');

	return { world, listing: page, paged: cursor !== undefined, returnTo: url.pathname + url.search };
}

// A preview always starts on the first page, even if the host page has its own cursor.
export async function playedCards<T>(
	request: Request,
	world: string,
	author: string,
	preview: (entry: directory.Entry) => T
) {
	const listing = await characters(request, world, { author }).catch(() => null);

	if (!listing) return null;
	const limit = 4;

	return {
		author,
		cards: listing.characters.slice(0, limit).map(preview),
		more: listing.characters.length > limit || listing.cursor !== undefined
	};
}

async function characters(request: Request, world: string, filters: Filters, cursor?: string) {
	try {
		const page = await serverQuery<directory.ListWorldCharactersOutput>(
			request,
			directory.ListWorldCharactersNsid,
			{ world, ...filters, cursor }
		);

		if (
			!page.characters.every(
				({ author, card }) =>
					(!filters.author || filters.author === author) &&
					cardMatches(card, author, filters.rkey ?? card.rkey)
			)
		) {
			throw new Error('Unexpected public character');
		}

		return page;
	} catch (cause) {
		if (cause instanceof XrpcError) {
			if (cause.status === 404) error(404, 'Character not found in this World.');

			if (cause.status === 400) error(400, 'Invalid character page.');
		}

		error(502, 'Could not load characters from this World.');
	}
}
