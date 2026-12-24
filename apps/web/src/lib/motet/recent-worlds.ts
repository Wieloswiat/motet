import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
import { isString } from '#lib/text.js';
import { storedWorldDid, validWorldHandle, worldHandle, worldLabel } from './world-name.js';

export interface RecentWorld {
	actor: string;
	name: string;
	handle?: string;
}

const STORAGE_KEY = 'motet.recentWorlds.v1';
const PAUSED = 'motet.recentWorlds.paused.v1';
const MAX_RECENT = 6;
const MAX_STORED = 32_768;

// Only public visits go in device history. Older clients saved a handle instead of a DID.
function validVisit(entry: Partial<RecentWorld> | null): entry is RecentWorld {
	return (
		entry != null &&
		(storedWorldDid(entry.actor) || validWorldHandle(entry.actor)) &&
		isString(entry.name) &&
		entry.name.length > 0 &&
		(entry.handle === undefined || validWorldHandle(entry.handle))
	);
}

export function historyEnabled(): boolean {
	return window.localStorage.getItem(PAUSED) === null;
}

export function setHistoryEnabled(enabled: boolean): void {
	if (enabled) window.localStorage.removeItem(PAUSED);
	else window.localStorage.setItem(PAUSED, 'true');
}

export function clearHistory(): void {
	window.localStorage.removeItem(STORAGE_KEY);
}

export function watchHistory(refresh: () => void): () => void {
	function onChange(event: StorageEvent) {
		if (!event.key || event.key === STORAGE_KEY || event.key === PAUSED) refresh();
	}

	refresh();
	window.addEventListener('storage', onChange);

	return () => window.removeEventListener('storage', onChange);
}

export function readRecentWorlds(): RecentWorld[] {
	if (typeof window === 'undefined') return [];

	try {
		if (!historyEnabled()) return [];
		const raw = window.localStorage.getItem(STORAGE_KEY);

		if (!raw || raw.length > MAX_STORED) return [];

		const parsed: (Partial<RecentWorld> | null)[] = JSON.parse(raw);

		if (!Array.isArray(parsed)) return [];

		const visits: RecentWorld[] = [];

		for (const entry of parsed.slice(0, MAX_RECENT)) {
			if (validVisit(entry) && !visits.some((visit) => visit.actor === entry.actor)) {
				visits.push(entry);
			}
		}

		return visits;
	} catch {
		return [];
	}
}

export function recordRecentWorld(world: defs.World): void {
	if (typeof window === 'undefined') return;

	// Old entries linked by handle. Replace those on the first visit by DID,
	// but keep other DIDs even if the handle later changes hands.
	const handle = worldHandle(world);

	const next: RecentWorld[] = [{ actor: world.did, name: worldLabel(world), handle }];

	for (const entry of readRecentWorlds()) {
		if (entry.actor === world.did || entry.actor.toLowerCase() === handle?.toLowerCase()) continue;

		if (handle && entry.handle?.toLowerCase() === handle.toLowerCase()) {
			// The previous owner must not still appear to hold this handle.
			const name = entry.name === entry.handle ? worldLabel({ did: entry.actor }) : entry.name;
			next.push({ actor: entry.actor, name });
		} else {
			next.push(entry);
		}

		if (next.length === MAX_RECENT) break;
	}

	try {
		const raw = JSON.stringify(next);

		if (raw.length <= MAX_STORED && historyEnabled()) window.localStorage.setItem(STORAGE_KEY, raw);
	} catch {
		// Ignore private-browsing or quota failures; recent Worlds are a convenience aid.
	}
}
