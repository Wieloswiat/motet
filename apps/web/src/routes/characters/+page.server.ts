import { personalCards } from './mine.server.js';
import { characterContext } from './context.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, url, parent }) => {
	const { session } = await parent();
	const context = characterContext(url.searchParams.get('world'), null);
	const cursor = url.searchParams.get('cursor') ?? undefined;

	const listing = session ? await personalCards(request, session.did, cursor) : null;

	return { listing, context, older: cursor !== undefined };
};
