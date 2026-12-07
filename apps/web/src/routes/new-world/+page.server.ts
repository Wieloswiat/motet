import type { PageServerLoad } from './$types';

export const load: PageServerLoad = () => ({
	worldHandleDomain: process.env.MOTET_WORLD_HANDLE_DOMAIN?.trim() || null
});
