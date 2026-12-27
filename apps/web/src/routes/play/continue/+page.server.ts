import { error } from '@sveltejs/kit';
import { memberPlayStatus } from '#lib/server/member-play.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent, request, setHeaders }) => {
	setHeaders({ 'referrer-policy': 'no-referrer' });

	if (process.env.MOTET_WEB_MEMBERS_PLAY !== 'true') error(404, 'Page not found');

	const { session } = await parent();
	const status = await memberPlayStatus(request, session !== null);

	return {
		memberPlay: status.kind,
		pending: status.kind === 'available' ? status.status.pending : null,
		...(status.kind === 'available' && {
			tableAvailable: status.status.tableAvailable,
			progressAvailable: status.status.progressAvailable,
			draftAvailable: status.status.draftAvailable
		}),
		postingAvailable: status.kind === 'available' && status.status.postingAvailable === true
	};
};
