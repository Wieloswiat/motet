import { at_motet_pilot_getlore as api } from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { serverQuery } from '#lib/server/appview.js';
import { byteLength } from '#lib/text.js';
import { publicWorld } from '../world.server.js';
import type { PageServerLoad } from './$types';

export const load: PageServerLoad = async ({ request, params, url }) => {
	const world = await publicWorld(request, params.world);
	const q = url.searchParams.get('q')?.trim() || undefined;
	const page = url.searchParams.get('page') ?? undefined;
	const version = url.searchParams.get('version') ?? undefined;
	const create = url.searchParams.has('new');
	const parent = create ? (url.searchParams.get('parent') ?? undefined) : undefined;
	let lore: api.GetLoreOutput | undefined;
	let issue = '';

	if (q && byteLength(q) > 240) issue = 'Try a shorter search.';
	else {
		try {
			lore = await serverQuery<api.GetLoreOutput>(
				request,
				api.GetLoreNsid,
				{ world: world.did, page, version, q },
				{ timeoutMs: 8000 }
			);
		} catch (error) {
			if (error instanceof XrpcError && (error.status === 404 || error.status === 400)) {
				issue =
					page || version
						? 'This page or revision isn’t available.'
						: 'Public lore isn’t available in this World.';
			} else issue = 'Couldn’t load lore. Please try again.';
		}
	}

	return { world, lore, q, create, parent, version, issue };
};
