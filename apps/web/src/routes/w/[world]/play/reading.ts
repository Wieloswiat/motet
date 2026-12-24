import type { at_motet_pilot_querydefs } from '@motet/lexicons';
import { storedWorldDid } from '#lib/motet/world-name.js';
import { isString } from '#lib/text.js';
import { isSceneKey } from './records.js';

export type Place = Pick<at_motet_pilot_querydefs.Place, 'epoch' | 'seq'>;

export type SavedPlace = Place & { world: string; scene: string };

// Each entry costs one public getScene lookup on Home. Never cache scene text or titles.
const maxPlaces = 6;

function storageKey(account: string): string {
	return `motet.publicPlaces.v1:${account}`;
}

function validPlace({ epoch, seq }: Place): boolean {
	return Number.isSafeInteger(epoch) && epoch >= 0 && Number.isSafeInteger(seq) && seq >= 0;
}

function validEntry(entry: SavedPlace): boolean {
	// The browser store may contain arbitrary JSON, including path segments.
	return (
		entry != null &&
		storedWorldDid(entry.world) &&
		isString(entry.scene) &&
		isSceneKey(entry.scene) &&
		validPlace(entry)
	);
}

export function readPlaces(account: string): SavedPlace[] {
	try {
		const raw = window.localStorage.getItem(storageKey(account));

		if (!raw || raw.length > 20000) return [];
		const parsed: SavedPlace[] = JSON.parse(raw);

		if (!Array.isArray(parsed)) return [];

		const places: SavedPlace[] = [];

		for (const entry of parsed.slice(0, maxPlaces)) {
			if (!validEntry(entry)) continue;
			const { world, scene, epoch, seq } = entry;

			if (!places.some((place) => place.world === world && place.scene === scene)) {
				places.push({ world, scene, epoch, seq });
			}
		}

		return places;
	} catch {
		return [];
	}
}

// Do not discard places another tab added after the reader reviewed this list.
export function clearPlaces(account: string, expected: SavedPlace[]): boolean {
	if (JSON.stringify(readPlaces(account)) !== JSON.stringify(expected)) return false;

	window.localStorage.removeItem(storageKey(account));

	return true;
}

export function setPlace(
	account: string,
	world: string,
	scene: string,
	place: Place | null
): boolean {
	const remaining = readPlaces(account).filter(
		(entry) => entry.world !== world || entry.scene !== scene
	);

	if (place) {
		const entry = { world, scene, epoch: place.epoch, seq: place.seq };

		if (!validEntry(entry)) return false;
		remaining.unshift(entry);
	}

	try {
		window.localStorage.setItem(storageKey(account), JSON.stringify(remaining.slice(0, maxPlaces)));

		return true;
	} catch {
		return false;
	}
}

export function parsePlace(value: string | null): Place | undefined {
	if (!value || !/^\d{1,16}:\d{1,16}$/.test(value)) return undefined;
	const [epoch, seq] = value.split(':').map(Number);

	return validPlace({ epoch, seq }) ? { epoch, seq } : undefined;
}

// getScene starts strictly after its cursor. Include the marked post itself for
// context, or the next visible post if the marked one has since disappeared.
export function cursorBefore(place?: Place): string | undefined {
	if (!place) return undefined;

	if (place.seq > 0) return `${place.epoch}:${place.seq - 1}`;

	return place.epoch > 0 ? `${place.epoch - 1}:9223372036854775807` : undefined;
}
