import { error } from '@sveltejs/kit';
import { directoryPage } from '../../directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, url }) => {
	const { author, rkey } = params;
	const { listing, ...page } = await directoryPage(request, params.world, url, { author, rkey });
	const [entry] = listing.characters;

	if (!entry) error(404, 'Character not found in this World.');

	return { ...page, entry, scenes: listing.scenes ?? [], cursor: listing.cursor };
};
