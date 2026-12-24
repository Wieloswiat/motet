import { error, redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ parent }) => {
	const { session, canManageInvites } = await parent();

	if (!session || !canManageInvites) error(404, 'Page not found.');
	redirect(303, resolve('/settings#invites'));
};
