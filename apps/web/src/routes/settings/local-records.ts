import { storedWorldDid } from '#lib/motet/world-name.js';
import { readPlaces } from '../w/[world]/play/reading.js';
import { isSceneKey } from '../w/[world]/play/records.js';
import {
	draftDestinations,
	readDraft,
	UnreadableDraft,
	type Destination,
	type SavedDraft
} from '../w/[world]/play/[scene]/public-draft.js';

export function localRecords(author: string) {
	const drafts: { destination: Destination; saved: SavedDraft }[] = [];
	let unreadable = 0;

	for (const destination of draftDestinations(author)) {
		if (!storedWorldDid(destination.world) || !isSceneKey(destination.scene)) {
			unreadable++;
			continue;
		}

		try {
			const saved = readDraft(destination);

			if (saved) drafts.push({ destination, saved });
		} catch (error) {
			if (!(error instanceof UnreadableDraft)) throw error;
			unreadable++;
		}
	}

	return { author, drafts, unreadable, places: readPlaces(author) };
}

export type LocalRecords = ReturnType<typeof localRecords>;

// A downloaded copy must not contain raw storage fields or a post retry ID.
export function exportRecords({ author, drafts, places }: LocalRecords): string {
	const copies = drafts.map(({ destination: { world, scene }, saved }) => {
		const { body, register, character, roll, reply } = saved.draft;

		return { world, scene, body, register, character, roll, reply };
	});

	return JSON.stringify({ author, drafts: copies, places }, null, 2);
}
