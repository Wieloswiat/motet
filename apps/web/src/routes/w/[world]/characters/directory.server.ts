import { error } from '@sveltejs/kit';
import { at_motet_pilot_listworldcharacters as directory } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from '../../../characters/card.js';

export async function characters(
	request: Request,
	world: string,
	url: URL,
	filters: { author?: string; q?: string; rkey?: string }
) {
	try {
		const page = await serverQuery<directory.ListWorldCharactersOutput>(
			request,
			directory.ListWorldCharactersNsid,
			{ world, ...filters, cursor: url.searchParams.get('cursor') ?? undefined }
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
			if (cause.status === 404) error(404, 'No public appearance in this World.');

			if (cause.status === 400) error(400, 'Invalid character page.');
		}

		error(502, 'Could not load characters from this World.');
	}
}
