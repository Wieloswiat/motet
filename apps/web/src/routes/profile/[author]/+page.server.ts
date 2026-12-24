import { error } from '@sveltejs/kit';
import { at_motet_pilot_getpublicprofile as get } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { cardMatches } from '../../characters/card.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params }) => {
	const { author } = params;
	const missing = 'No public profile found. New profiles may take a moment to appear.';

	if (!author.startsWith('did:')) error(404, missing);

	try {
		const { profile, handle, characters } = await serverQuery<get.GetPublicProfileOutput>(
			request,
			get.GetPublicProfileNsid,
			{ author }
		);

		if (
			profile.author !== author ||
			!profile.cid ||
			!characters.every((card) => cardMatches(card, author, card.rkey))
		) {
			throw new Error('Unexpected public profile');
		}

		return { profile, handle, characters };
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 404 || cause.status === 400))
			error(404, missing);
		error(502, 'Could not load this profile.');
	}
};
