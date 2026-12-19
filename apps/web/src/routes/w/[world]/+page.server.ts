import { at_motet_pilot_listscenes } from '@motet/lexicons';
import { serverQuery } from '#lib/server/appview.js';
import { decodeScene, type SceneView } from './play/records.js';
import { publicWorld } from './world.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ params, request }) => {
	const world = await publicWorld(request, params.world);
	const scenes: SceneView[] = [];
	let hasMoreScenes = false;
	let invalidScenes = false;
	let scenesUnavailable = false;

	try {
		const result = await serverQuery<at_motet_pilot_listscenes.ListScenesOutput>(
			request,
			at_motet_pilot_listscenes.ListScenesNsid,
			{ actor: world.did }
		);

		hasMoreScenes = result.cursor !== undefined;

		for (const record of result.scenes) {
			const scene = decodeScene(record, world.did);

			if (scene === null) invalidScenes = true;
			else scenes.push(scene);
		}
	} catch {
		scenesUnavailable = true;
	}

	return { world, scenes, hasMoreScenes, invalidScenes, scenesUnavailable };
};
