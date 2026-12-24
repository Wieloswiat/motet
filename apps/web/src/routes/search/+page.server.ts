import { redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { worldAddress } from '../world-target.js';
import { listWorlds } from '../worlds.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent, request, url }) => {
	const q = url.searchParams.get('q')?.trim() ?? '';
	const actor = worldAddress(q);

	if (actor) redirect(303, resolve('/w/[world]', { world: encodeURIComponent(actor) }));

	const mine = !q && url.searchParams.get('mine') === '1';
	const cursor = url.searchParams.get('cursor') ?? undefined;
	const { session } = await parent();

	const listing =
		mine && !session ? null : await listWorlds(request, mine ? { mine: true } : { q }, 24, cursor);

	return { q, mine, paged: cursor !== undefined, listing };
};
