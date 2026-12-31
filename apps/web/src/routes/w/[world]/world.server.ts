import { error } from '@sveltejs/kit';
import { at_motet_pilot_getworld as getWorld } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { storedWorldDid } from '#lib/motet/world-name.js';
import { serverQuery } from '#lib/server/appview.js';
import { listWorlds } from '../../worlds.server.js';
import type { PageServerLoadEvent } from './$types';

export async function worldPage({
	request,
	params,
	url
}: Pick<PageServerLoadEvent, 'request' | 'params' | 'url'>) {
	// Management still needs the identity to resume an interrupted visibility change.
	return { world: await worldIdentity(request, params.world), returnTo: url.pathname };
}

export async function publicWorld(request: Request, actor: string) {
	const world = await worldIdentity(request, actor);

	// Both a newly indexed World and one that stopped public reads can still have
	// a handle but no public profile. Only the former appears in the directory.
	if (world.displayName) return world;
	const listing = await listWorlds(request, { world: world.did }, 1);

	if (!listing || listing === 'invalid') error(503, 'Could not check the public World directory.');

	if (listing.worlds[0]?.did !== world.did) error(404, 'World not found');

	return world;
}

async function worldIdentity(request: Request, actor: string) {
	let world: getWorld.GetWorldOutput;

	try {
		world = await serverQuery<getWorld.GetWorldOutput>(request, getWorld.GetWorldNsid, { actor });
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 400 || cause.status === 404))
			error(404, 'World not found');

		const status =
			cause instanceof XrpcError && cause.status >= 400 && cause.status <= 599 ? cause.status : 503;

		error(status, 'Could not load this World from the AppView. Please try again.');
	}

	if (!storedWorldDid(world.did) || (storedWorldDid(actor) && world.did !== actor))
		error(502, 'Unexpected World from the AppView.');

	return world;
}
