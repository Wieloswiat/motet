import { XrpcError } from '#lib/api.js';
import {
	readMemberScene,
	type MemberSceneChoice,
	type MemberScenePage,
	type Place
} from './api.js';
import { laterThan } from './page.js';
import { before, position } from './table.js';

// Keep only cursors, never old prose. Following a mark or a previous-page link
// is a fresh read of that choice, with the same checks as the first page.
export function reading() {
	let page = $state.raw<MemberScenePage>();
	let bookmark = $state.raw<Place>();
	let cursors = $state.raw<(Place | undefined)[]>([]);
	let warning = $state('');
	let generation = 0;

	function clear() {
		generation++;
		cursors = [];
		bookmark = undefined;
		page = undefined;
		warning = '';
	}

	async function update(actor: string, id: string, place?: Place) {
		const visit = generation;
		warning = '';

		try {
			const current = await position(actor, id, place);

			if (visit === generation && !document.hidden) bookmark = current;
		} catch (error) {
			if (visit !== generation || document.hidden) return;

			if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) throw error;
			warning = place
				? 'Couldn’t confirm the new reading position.'
				: 'Couldn’t check your reading position.';
		}
	}

	async function load(
		actor: string,
		selected: MemberSceneChoice,
		move: Move,
		{ track, current }: { track: boolean; current: () => boolean }
	) {
		const visit = ++generation;
		const live = () => visit === generation && current();
		// Another device may have advanced the mark since the last page or activity check.
		// A failed check is not the same as a confirmed first visit.
		const saved = move.kind === 'saved' ? await position(actor, selected.id) : undefined;

		if (!live()) return false;
		const next = cursorsFor(move, saved);
		const after = next.at(-1);
		const fresh = await readMemberScene(selected.id, after, actor);

		if (!live()) return false;

		if (move.kind === 'published') {
			const entry = fresh.places[0];
			// An admission can be withheld while the confirmation is in flight.

			if (
				entry?.kind !== 'post' ||
				entry.author !== actor ||
				entry.place.epoch !== move.place.epoch ||
				entry.place.seq !== move.place.seq
			) {
				throw new Error('Unconfirmed publication');
			}
		}

		// The mark and page share a refresh slot. Read the mark only once, never advance it.
		if (move.kind === 'saved') {
			bookmark = saved;
			warning = '';
		} else if (track) await update(actor, selected.id);

		if (!live()) return false;
		cursors = next;
		page = fresh;

		return true;
	}

	function cursorsFor(move: Move, saved?: Place) {
		switch (move.kind) {
			case 'first':
				return [undefined];
			case 'previous':
				return cursors.slice(0, -1);
			case 'refresh':
				return cursors;
			case 'published':
				return [before(move.place)];
			case 'next':
			case 'saved': {
				const after = move.kind === 'next' ? move.after : saved;

				return after ? [...cursors.slice(-63), after] : [undefined];
			}
		}
	}

	return {
		clear,
		load,
		update,
		get page() {
			return page;
		},
		get bookmark() {
			return bookmark;
		},
		get later() {
			return !!cursors.at(-1);
		},
		get previous() {
			return cursors.length > 1;
		},
		get warning() {
			return warning;
		},
		get beyondPage() {
			return !!page?.next && !!bookmark && !laterThan(page.next, bookmark);
		}
	};
}

export type Move =
	| { kind: 'first' | 'previous' | 'refresh' | 'saved' }
	| { kind: 'next'; after: Place }
	| { kind: 'published'; place: Place };
