import { redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { personalCards } from '../../../characters/mine.server.js';
import { publicWorld } from '../world.server.js';
import { characters } from './directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent, url }) => {
	const [world, { session }] = await Promise.all([publicWorld(request, params.world), parent()]);
	const mine = url.searchParams.get('show') === 'mine';
	const q = url.searchParams.get('q')?.trim() ?? '';
	const returnTo = url.pathname + url.search;

	if (mine && !session) redirect(303, resolve(`/sign-in?returnTo=${encodeURIComponent(returnTo)}`));

	const paged = url.searchParams.has('cursor');

	const [listing, personal] = await Promise.all([
		characters(request, world.did, url, {
			author: mine ? session?.did : undefined,
			q: q || undefined
		}),
		mine && session && !q && !paged ? personalCards(request, session.did) : undefined
	]);

	return { world, listing, returnTo, mine, q, paged, personal };
};
