import { error } from '@sveltejs/kit';
import { at_motet_pilot_getpubliccharacter as get } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from '../../../card.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params }) => {
	const { author, rkey } = params;

	try {
		const card = await serverQuery<get.GetPublicCharacterOutput>(
			request,
			get.GetPublicCharacterNsid,
			{ author, rkey }
		);

		if (!cardMatches(card, author, rkey)) throw new Error('Unexpected character');

		return { author, card };
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 404 || cause.status === 400)) {
			error(404, 'Public character not found. New cards may take a moment to appear.');
		}

		error(502, 'Could not load this character.');
	}
};
