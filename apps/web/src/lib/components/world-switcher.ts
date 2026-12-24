import {
	at_motet_pilot_listmyworlds as mine,
	type at_motet_pilot_querydefs as defs
} from '@motet/lexicons';
import { query } from '#lib/api.js';
import { preferences } from '#lib/inbox/client.js';
import { storedWorldDid } from '#lib/motet/world-name.js';
import { lastWorld } from '#lib/world-creation/receipt.js';

// Neither an admitted post nor watching a World establishes current membership.
export async function accountWorlds(actor: string, signal: AbortSignal) {
	const [posted, watched] = await Promise.allSettled([
		query<mine.ListMyWorldsOutput>(
			(url) =>
				fetch(url, {
					mode: 'same-origin',
					cache: 'no-store',
					redirect: 'error',
					headers: { accept: 'application/json', 'X-Motet-Account': actor },
					signal: AbortSignal.any([signal, AbortSignal.timeout(8000)])
				}),
			mine.ListMyWorldsNsid,
			{ limit: 12 }
		),
		preferences(actor, signal)
	]);

	const entries = new Map<string, { world: defs.World; notes: string[] }>();

	function include(world: defs.World, note: string) {
		if (!storedWorldDid(world.did)) return;
		const entry = entries.get(world.did);

		if (entry) entry.notes.push(note);
		else entries.set(world.did, { world, notes: [note] });
	}

	if (posted.status === 'fulfilled') {
		for (const world of posted.value.worlds) include(world, 'Public posts');
	}

	if (watched.status === 'fulfilled') {
		for (const sub of watched.value.subscriptions) {
			if (sub.following && !sub.scene)
				include({ did: sub.world, displayName: sub.worldName }, 'Watching');
		}
	}

	if (posted.status === 'fulfilled' || watched.status === 'fulfilled') {
		const created = lastWorld(actor);

		if (created) include(created, 'Started here');
	}

	return {
		entries,
		more: posted.status === 'fulfilled' && !!posted.value.cursor,
		incomplete: posted.status === 'rejected' || watched.status === 'rejected'
	};
}
