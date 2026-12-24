import { error } from '@sveltejs/kit';
import type { PageServerLoad } from './$types';

// Keep codes out of SSR, navigation preloads and serialized page data.
export const load: PageServerLoad = async ({ parent }) => {
	const { session, canManageInvites } = await parent();

	if (!session || !canManageInvites) error(404, 'Page not found.');

	return { operator: session.did };
};
