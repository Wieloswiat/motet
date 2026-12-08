export interface RecentWorld {
	actor: string;
	name: string;
}

const STORAGE_KEY = 'motet.recentWorlds.v1';
const MAX_RECENT = 6;

export function readRecentWorlds(): RecentWorld[] {
	if (typeof window === 'undefined') return [];

	try {
		const raw = window.localStorage.getItem(STORAGE_KEY);

		if (!raw) return [];

		const parsed: RecentWorld[] = JSON.parse(raw);

		if (!Array.isArray(parsed)) return [];

		return parsed
			.filter(
				(entry) =>
					entry !== null && entry !== undefined && entry.actor?.length > 0 && entry.name?.length > 0
			)
			.slice(0, MAX_RECENT);
	} catch {
		return [];
	}
}

export function recordRecentWorld(actor: string, name: string): void {
	if (typeof window === 'undefined' || !actor.trim()) return;

	const cleanActor = actor.trim();
	const cleanName = name.trim() || cleanActor;

	const existing = readRecentWorlds().filter(
		(entry) => entry.actor.toLowerCase() !== cleanActor.toLowerCase()
	);

	const next = [{ actor: cleanActor, name: cleanName }, ...existing].slice(0, MAX_RECENT);

	try {
		window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
	} catch {
		// Ignore private-browsing or quota failures; recent Worlds are a convenience aid.
	}
}
