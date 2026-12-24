import { error } from '@sveltejs/kit';
import { publicWorld } from '../../../world.server.js';
import { characters } from '../../directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, url }) => {
	const world = await publicWorld(request, params.world);
	const { author, rkey } = params;

	const {
		characters: [entry],
		scenes,
		cursor
	} = await characters(request, world.did, url, { author, rkey });

	if (!entry) error(404, 'No public appearance in this World.');

	return {
		world,
		entry,
		scenes: scenes ?? [],
		cursor,
		paged: url.searchParams.has('cursor'),
		returnTo: url.pathname + url.search
	};
};
