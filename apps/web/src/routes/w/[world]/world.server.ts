import { error } from '@sveltejs/kit';
import { at_motet_pilot_getworld as getWorld } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import type { PageServerLoadEvent } from './$types';

export async function worldPage({
	request,
	params,
	url
}: Pick<PageServerLoadEvent, 'request' | 'params' | 'url'>) {
	return { world: await publicWorld(request, params.world), returnTo: url.pathname };
}

export async function publicWorld(request: Request, actor: string) {
	try {
		return await serverQuery<getWorld.GetWorldOutput>(request, getWorld.GetWorldNsid, { actor });
	} catch (cause) {
		if (cause instanceof XrpcError && (cause.status === 400 || cause.status === 404))
			error(404, 'World not found');

		const status =
			cause instanceof XrpcError && cause.status >= 400 && cause.status <= 599 ? cause.status : 503;

		error(status, 'Could not load this World from the AppView. Please try again.');
	}
}
