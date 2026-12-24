import { error, redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { characterContext } from '../../../../characters/context.js';
import { publicWorld } from '../../world.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent, url }) => {
	const [world, { session, sessionUnavailable }] = await Promise.all([
		publicWorld(request, params.world),
		parent()
	]);

	if (sessionUnavailable) error(503, 'Could not check your account.');
	const context = characterContext(world.did, url.searchParams.get('scene'));

	if (!session) {
		const route = { world: encodeURIComponent(world.did) };

		const returnTo = context?.scene
			? resolve(`/w/[world]/characters/new?scene=${encodeURIComponent(context.scene)}`, route)
			: resolve('/w/[world]/characters/new', route);

		redirect(303, resolve(`/sign-in?returnTo=${encodeURIComponent(returnTo)}`));
	}

	return { world, context, player: session };
};
