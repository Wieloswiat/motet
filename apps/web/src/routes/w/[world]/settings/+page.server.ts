import { worldPage } from '../world.server.js';
import { characters } from '../characters/directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async (event) => {
	const [page, { session }] = await Promise.all([worldPage(event), event.parent()]);

	if (!session) return { ...page, cards: null };

	// The directory is optional: a failed lookup must not block a player from leaving.
	const listing = await characters(event.request, page.world.did, event.url, {
		author: session.did
	}).catch(() => null);

	const cards =
		listing?.characters.slice(0, 4).map(({ card, sceneCount, posts }) => ({
			name: card.name,
			rkey: card.rkey,
			sceneCount,
			posts
		})) ?? null;

	return { ...page, cards };
};
