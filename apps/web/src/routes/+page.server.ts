import { memberPlayStatus } from '#lib/server/member-play.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent, request }) => ({
	memberPlay: (await memberPlayStatus(request, (await parent()).session !== null)) !== null
});
