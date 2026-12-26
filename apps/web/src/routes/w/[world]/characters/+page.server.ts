import { error, redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { directoryPage } from './directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, parent, url }) => {
	const mine = url.searchParams.get('show') === 'mine';
	const q = url.searchParams.get('q')?.trim() ?? '';
	const filters = { q: q || undefined };

	async function ownCards() {
		const { session, sessionUnavailable } = await parent();

		if (sessionUnavailable) error(503, 'Could not check your account.');

		if (!session) {
			const returnTo = url.pathname + url.search;
			redirect(303, resolve(`/sign-in?returnTo=${encodeURIComponent(returnTo)}`));
		}

		return { ...filters, author: session.did };
	}

	const page = await directoryPage(request, params.world, url, mine ? ownCards() : filters);

	return { ...page, mine, q };
};
