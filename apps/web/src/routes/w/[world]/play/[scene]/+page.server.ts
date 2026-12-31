import { error } from '@sveltejs/kit';
import { at_motet_pilot_getscene } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { publicWorld } from '../../world.server.js';
import { cursorBefore, parsePlace } from '../reading.js';
import type { PageServerLoadEvent } from './$types';

export async function load({
	request,
	params,
	url
}: Pick<PageServerLoadEvent, 'request' | 'params' | 'url'>) {
	const from = parsePlace(url.searchParams.get('from'));
	const requestedCharacter = url.searchParams.get('character');
	let scenePage: at_motet_pilot_getscene.GetSceneOutput | null = null;

	try {
		scenePage = await serverQuery<at_motet_pilot_getscene.GetSceneOutput>(
			request,
			at_motet_pilot_getscene.GetSceneNsid,
			{ actor: params.world, scene: params.scene, limit: 100, cursor: cursorBefore(from) }
		);
	} catch (cause) {
		if (cause instanceof XrpcError && cause.status === 400) error(404, 'Scene not found');

		if (!(cause instanceof XrpcError && cause.status === 404))
			error(502, 'Could not load this scene from the AppView');
	}

	// Only a just-opened scene needs a separate lookup. Poll for it by DID,
	// never by a handle which might have changed hands between requests.
	const world = scenePage ? scenePage.world : await publicWorld(request, params.world);

	return {
		world,
		...(from && { from }),
		...(requestedCharacter && { requestedCharacter }),
		scenePage,
		sceneKey: params.scene,
		returnTo: url.pathname + url.search
	};
}
