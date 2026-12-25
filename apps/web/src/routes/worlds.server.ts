import {
	at_motet_pilot_listmyworlds as mine,
	at_motet_pilot_searchworlds as search
} from '@motet/lexicons';
import { XrpcError } from '#lib/api.js';
import { AppViewConfigError, serverQuery } from '#lib/server/appview.js';

// A stalled shelf must not hide the rest of Home, including the member access link.
export async function listWorlds(
	request: Request,
	selection: { mine: true } | { q?: string; archived?: boolean },
	limit: number,
	cursor?: string
) {
	try {
		if ('mine' in selection) {
			return await serverQuery<mine.ListMyWorldsOutput>(
				request,
				mine.ListMyWorldsNsid,
				{ limit, cursor },
				{ timeoutMs: 2500 }
			);
		}

		return await serverQuery<search.SearchWorldsOutput>(
			request,
			search.SearchWorldsNsid,
			{ q: selection.q, archived: selection.archived, limit, cursor },
			{ timeoutMs: 2500 }
		);
	} catch (error) {
		if (error instanceof AppViewConfigError) throw error;

		if (error instanceof XrpcError && error.status === 400) return 'invalid' as const;

		return null;
	}
}
