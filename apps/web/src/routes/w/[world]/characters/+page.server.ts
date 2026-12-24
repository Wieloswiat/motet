import { redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { publicWorld } from '../world.server.js';
import { characters } from './directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent, url }) => {
	const [world, { session }] = await Promise.all([publicWorld(request, params.world), parent()]);
	const mine = url.searchParams.get('show') === 'mine';
	const q = url.searchParams.get('q')?.trim() ?? '';
	const returnTo = url.pathname + url.search;

	if (mine && !session) redirect(303, resolve(`/sign-in?returnTo=${encodeURIComponent(returnTo)}`));

	const listing = await characters(request, world.did, url, {
		author: mine ? session?.did : undefined,
		q: q || undefined
	});

	return { world, listing, returnTo, mine, q, paged: url.searchParams.has('cursor') };
};
