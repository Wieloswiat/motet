import { error } from '@sveltejs/kit';
import { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from './card.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, url, parent }) => {
	const { session } = await parent();
	const cursor = url.searchParams.get('cursor') ?? undefined;

	if (!session) return { listing: null };

	try {
		const listing = await serverQuery<list.ListCharactersOutput>(request, list.ListCharactersNsid, {
			cursor
		});

		if (!listing.characters.every((card) => cardMatches(card, session.did, card.rkey)))
			return { listing: null };

		return { listing, older: cursor !== undefined };
	} catch (cause) {
		if (cause instanceof XrpcError && cause.status === 400) error(400, 'Invalid character page');

		return { listing: null };
	}
};
