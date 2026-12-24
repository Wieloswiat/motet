import { redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import {
	at_motet_pilot_search as search,
	at_motet_pilot_searchworlds as worlds
} from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { AppViewConfigError, serverQuery } from '#lib/server/appview.js';
import { worldAddress } from '../world-target.js';
import { listWorlds } from '../worlds.server.js';
import { parameters, readSearch, type Kind, type Search } from './search.js';
import type { PageServerLoad } from './$types';

interface Group {
	kind: Kind;
	cursor?: string;
	worlds?: worlds.SearchWorldsOutput['worlds'];
	hits?: search.Hit[];
	error?: 'invalid' | 'unavailable';
}

async function results(
	request: Request,
	filters: Search,
	kind: Kind,
	cursor?: string
): Promise<Group> {
	const params = parameters(filters, kind, cursor);
	params.set('limit', filters.kind === 'all' ? '3' : '24');

	// Only the web query uses quotation marks; the AppView receives literal text.
	if (filters.phrase) params.set('q', filters.q);

	try {
		if (kind === 'worlds') {
			params.delete('kind');
			// searchWorlds otherwise treats the entire query as a phrase.
			params.set('exact', String(filters.exact));

			const page = await serverQuery<worlds.SearchWorldsOutput>(
				request,
				worlds.SearchWorldsNsid,
				Object.fromEntries(params),
				{ timeoutMs: 2500 }
			);

			return { kind, worlds: page.worlds, cursor: page.cursor };
		}

		const page = await serverQuery<search.SearchOutput>(
			request,
			search.SearchNsid,
			Object.fromEntries(params),
			{ timeoutMs: 2500 }
		);

		return { kind, hits: page.hits, cursor: page.cursor };
	} catch (error) {
		if (error instanceof AppViewConfigError) throw error;

		return {
			kind,
			error: error instanceof XrpcError && error.status === 400 ? 'invalid' : 'unavailable'
		};
	}
}

export const load: PageServerLoad = async ({ parent, request, url }) => {
	const params = url.searchParams;
	const q = params.get('q')?.trim() ?? '';
	const actor = worldAddress(q);

	// Only the header's quick search interprets a bare address as navigation.
	if (actor && !params.has('kind'))
		redirect(303, resolve('/w/[world]', { world: encodeURIComponent(actor) }));

	const filters = readSearch(params);
	const mine = !q && !params.has('kind') && params.get('mine') === '1';
	const cursor = params.get('cursor') ?? undefined;
	const { session } = await parent();

	const [yours, groups] = await Promise.all([
		session
			? listWorlds(request, { mine: true }, mine ? 24 : 100, mine ? cursor : undefined)
			: null,
		mine || filters.issue
			? []
			: Promise.all(filters.groups.map((kind) => results(request, filters, kind, cursor)))
	]);

	return { filters, mine, paged: cursor !== undefined, yours, groups };
};
