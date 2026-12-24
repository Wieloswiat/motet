import { error } from '@sveltejs/kit';
import { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from './card.js';

export async function personalCards(request: Request, did: string, cursor?: string) {
	try {
		const listing = await serverQuery<list.ListCharactersOutput>(request, list.ListCharactersNsid, {
			cursor
		});

		if (!listing.characters.every((card) => cardMatches(card, did, card.rkey))) return null;

		return listing;
	} catch (cause) {
		if (cursor !== undefined && cause instanceof XrpcError && cause.status === 400)
			error(400, 'Invalid character page');

		return null;
	}
}
