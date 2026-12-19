import { publicWorld } from '../world.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, url }) => ({
	world: await publicWorld(request, params.world),
	returnTo: url.pathname
});
