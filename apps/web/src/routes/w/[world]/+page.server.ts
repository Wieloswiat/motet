import { at_motet_pilot_listscenes } from '@motet/lexicons';
import { serverQuery } from '#lib/server/appview.js';
import { playedCards } from './characters/directory.server.js';
import { decodeScene, type SceneView } from './play/records.js';
import { publicWorld } from './world.server.js';
import type { PageServerLoad } from './$types';

async function publicScenes(request: Request, world: string) {
	const scenes: SceneView[] = [];
	let invalidScenes = false;

	try {
		const result = await serverQuery<at_motet_pilot_listscenes.ListScenesOutput>(
			request,
			at_motet_pilot_listscenes.ListScenesNsid,
			{ actor: world, limit: 100 }
		);

		for (const record of result.scenes) {
			const scene = decodeScene(record, world);

			if (scene === null) invalidScenes = true;
			else scenes.push(scene);
		}

		return {
			scenes,
			hasMoreScenes: result.cursor !== undefined,
			invalidScenes,
			scenesUnavailable: false
		};
	} catch {
		return { scenes: [], hasMoreScenes: false, invalidScenes: false, scenesUnavailable: true };
	}
}

export const load: PageServerLoad = async ({ params, request, parent }) => {
	const [world, { session }] = await Promise.all([publicWorld(request, params.world), parent()]);

	const [listing, played] = await Promise.all([
		publicScenes(request, world.did),
		session
			? playedCards(request, world.did, session.did, ({ card, sceneCount }) => ({
					name: card.name,
					rkey: card.rkey,
					sceneCount
				}))
			: null
	]);

	return { world, ...listing, played };
};
