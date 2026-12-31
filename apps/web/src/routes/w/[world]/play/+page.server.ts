import { error } from '@sveltejs/kit';
import { at_motet_pilot_listscenes } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { storedWorldDid } from '#lib/motet/world-name.js';
import { serverQuery } from '#lib/server/appview.js';
import { publicWorld } from '../world.server.js';
import type { PageServerLoadEvent } from './$types';

export async function load({
	request,
	params,
	url
}: Pick<PageServerLoadEvent, 'request' | 'params' | 'url'>) {
	const pendingWorld = publicWorld(request, params.world);
	const cursor = url.searchParams.get('cursor') ?? undefined;

	// Resolve handles once. A second lookup could return a different World's scenes.
	const pendingScenes = storedWorldDid(params.world)
		? scenes(request, params.world, cursor)
		: pendingWorld.then(({ did }) => scenes(request, did, cursor));

	const [world, listing] = await Promise.all([pendingWorld, pendingScenes]);

	return { world, listing, returnTo: url.pathname + url.search };
}

async function scenes(request: Request, actor: string, cursor?: string) {
	try {
		return await serverQuery<at_motet_pilot_listscenes.ListScenesOutput>(
			request,
			at_motet_pilot_listscenes.ListScenesNsid,
			{ actor, limit: 100, cursor }
		);
	} catch (cause) {
		if (cause instanceof XrpcError && cause.status === 404) error(404, 'World not found');
		error(502, 'Could not load scenes from the AppView');
	}
}
