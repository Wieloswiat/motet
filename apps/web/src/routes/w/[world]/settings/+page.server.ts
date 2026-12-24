import { worldPage } from '../world.server.js';
import { portraitUrl } from '../../../characters/portrait.js';
import { playedCards } from '../characters/directory.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async (event) => {
	const [page, { session }] = await Promise.all([worldPage(event), event.parent()]);

	const played = session
		? await playedCards(
				event.request,
				page.world.did,
				session.did,
				({ author, card, sceneCount, posts }) => ({
					name: card.name,
					rkey: card.rkey,
					portrait: portraitUrl(author, card),
					sceneCount,
					posts
				})
			)
		: null;

	return { ...page, played };
};
