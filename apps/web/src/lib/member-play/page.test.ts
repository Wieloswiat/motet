import { describe, expect, it, vi } from 'vitest';
import { readMemberScene } from './api.js';
import { decodeMemberScenePage, type JsonValue } from './page.js';

const title = 'A quiet scene';
const place = { epoch: 1, seq: 2 };
const author = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const createdAt = '2026-12-24T00:01:02.123456Z';
const post = { kind: 'post', place, author, body: 'Same text', register: 'in-character' };
const withheld = { kind: 'withheld', place };
const roll = { count: 2, sides: 6, modifier: -3, faces: [1, 6], total: 4 };

function page(places: JsonValue[], next?: JsonValue) {
	return next === undefined ? { title, places } : { title, places, next };
}

describe('decodeMemberScenePage', () => {
	it('preserves identical bodies at distinct places and permits text-free places', () => {
		const second = {
			...post,
			author: 'did:web:player.test',
			createdAt,
			place: { epoch: 1, seq: 3 }
		};

		const last = { ...withheld, place: { epoch: 2, seq: 0 } };
		const input = page([post, second, last], last.place);
		expect(decodeMemberScenePage(input)).toEqual(input);
		expect(decodeMemberScenePage(page([]))).toEqual({ title, places: [] });
	});

	// A role lookup by ID alone could label another player's post, even a withheld place.
	it('accepts only assigned voices for IC posts and no identity on withheld places', () => {
		const role = { id: '3lkpm73o53k42', name: 'Birch', author };
		const named = { ...post, memberCharacter: role.id };
		const scene = { ...page([named]), memberRoles: [role] };
		expect(decodeMemberScenePage(scene)).toEqual(scene);
		expect(decodeMemberScenePage(page([named]))).toBeNull();
		expect(decodeMemberScenePage({ ...scene, memberRoles: [role, role] })).toBeNull();

		for (const invalid of [
			post,
			{ ...named, author: 'did:web:other.test' },
			{ ...named, register: 'out-of-character' },
			{ ...withheld, memberCharacter: role.id }
		]) {
			expect(decodeMemberScenePage({ ...scene, places: [invalid] })).toBeNull();
		}
	});

	// No named speaker on a tombstone, and no response marker without a matching result.
	it('requires a single IC byline and a visible result even when a player has roles', () => {
		const role = { id: '3lkpm73o53k42', name: 'Birch', author };
		const npc = { npcName: 'Keeper', npcAuthor: 'did:web:owner.test' };
		const named = { ...post, ...npc, roll, answeredRoll: true };
		const scene = { ...page([named]), memberRoles: [role] };
		expect(decodeMemberScenePage(scene)).toEqual(scene);

		for (const invalid of [
			{ ...named, memberCharacter: role.id },
			{ ...named, register: 'out-of-character' },
			{ ...named, npcName: ' ' },
			{ ...named, npcAuthor: '' },
			{ ...post, ...npc, answeredRoll: true },
			{ ...withheld, ...npc },
			{ ...withheld, answeredRoll: true }
		])
			expect(decodeMemberScenePage({ ...scene, places: [invalid] })).toBeNull();
	});

	// Re-checking the latest cast alone would erase bylines or relabel an earlier narration.
	it('keeps an old named post and a pre-assignment narration together after a recast', () => {
		const former = { id: '3lkpm73o53k42', name: 'Birch', author };
		const current = { ...former, id: '3lkpm73o53k43', name: 'Elm' };
		const named = { ...post, place: { epoch: 1, seq: 3 }, memberCharacter: former.id };

		const edited = {
			...page([post, named]),
			closed: true,
			memberHistory: [former],
			memberRoles: [current]
		};

		expect(decodeMemberScenePage(edited)).toEqual(edited);
		expect(decodeMemberScenePage({ ...edited, places: [withheld] })).toBeNull();
		expect(decodeMemberScenePage({ ...edited, memberRoles: [former] })).toBeNull();
		expect(decodeMemberScenePage({ ...edited, closed: 'true' })).toBeNull();
		expect(decodeMemberScenePage({ ...edited, memberHistory: [] })).toBeNull();
		expect(
			decodeMemberScenePage({
				...edited,
				memberHistory: [{ ...former, author: 'did:web:else.test' }]
			})
		).toBeNull();
	});

	it('keeps archive status across cursors and never treats malformed status as live', () => {
		for (const input of [page([post], place), page([post])]) {
			const history = { ...input, archived: true };
			expect(decodeMemberScenePage(history)).toEqual(history);
			expect(decodeMemberScenePage({ ...history, world: 'hidden' })).toBeNull();

			for (const archived of [false, null, 1, 'true']) {
				expect(decodeMemberScenePage({ ...input, archived })).toBeNull();
			}
		}
	});

	it('refuses the whole page if a withheld place carries content or identifiers', () => {
		const late = { ...withheld, place: { epoch: 1, seq: 3 } };

		for (const extra of [
			{ body: 'Do not render' },
			{ register: 'in-character' },
			{ uri: 'hidden' },
			{ author },
			{ createdAt },
			{ roll }
		]) {
			expect(decodeMemberScenePage(page([post, { ...late, ...extra }]))).toBeNull();
		}
	});

	// A plausible total must not excuse missing or impossible faces. One bad
	// result invalidates the response, rather than releasing part of the page.
	it('accepts a complete World roll and rejects inconsistent private pages', () => {
		const second = { ...post, place: { epoch: 1, seq: 3 }, createdAt };
		const input = page([post, { ...second, roll }]);
		expect(decodeMemberScenePage(input)).toEqual(input);

		for (const invalid of [
			null,
			{ ...roll, total: 7 },
			{ ...roll, faces: [0, 7] },
			{ ...roll, faces: [1.5, 5.5] },
			{ ...roll, faces: [1, 3, 3] },
			{ ...roll, extra: true },
			{ ...roll, sides: 1001 },
			{ ...roll, modifier: -1001, total: -994 },
			{ ...roll, count: 21, faces: Array(21).fill(1), total: 18 }
		]) {
			expect(decodeMemberScenePage(page([post, { ...second, roll: invalid }]))).toBeNull();
		}
	});

	it('requires recognized kinds and registers for admitted bodies', () => {
		for (const invalid of [
			{ ...post, kind: 'unknown' },
			{ ...post, register: 'unknown' },
			{ ...post, body: 42 },
			{ ...post, cid: 'hidden' },
			{ ...post, author: 'river.test' },
			{ ...post, author: 'did:plc:invalid' },
			{ ...post, createdAt: null },
			{ ...post, createdAt: '2026' },
			{ ...post, createdAt: '2026-12-24T01:00:00' }
		]) {
			expect(decodeMemberScenePage(page([invalid]))).toBeNull();
		}
	});

	it('bounds title and post source by UTF-8 bytes, not JavaScript code units', () => {
		const full = page([{ ...post, body: 'é'.repeat(32_768) }]);
		expect(decodeMemberScenePage(full)).toEqual(full);
		expect(decodeMemberScenePage(page([{ ...post, body: 'é'.repeat(32_769) }]))).toBeNull();
		expect(decodeMemberScenePage({ title: 'é'.repeat(601), places: [] })).toBeNull();
	});

	it('rejects invalid numbers and extra fields in both places and cursors', () => {
		const max = { epoch: 0xffff_ffff, seq: Number.MAX_SAFE_INTEGER };
		expect(decodeMemberScenePage(page([{ ...withheld, place: max }], max))).not.toBeNull();

		for (const invalid of [
			{ ...max, seq: max.seq + 1 },
			{ ...max, epoch: max.epoch + 1 },
			{ ...max, seq: -1 },
			{ ...max, seq: 0.5 },
			{ ...max, seq: '1' },
			{ ...max, record: 'hidden' }
		]) {
			expect(decodeMemberScenePage(page([{ ...withheld, place: invalid }]))).toBeNull();
			expect(decodeMemberScenePage(page([withheld], invalid))).toBeNull();
		}
	});

	it('rejects duplicates, stale pages, and next positions unavailable in the returned page', () => {
		expect(decodeMemberScenePage(page([post, withheld]))).toBeNull();
		expect(decodeMemberScenePage(page([post]), place)).toBeNull();
		expect(decodeMemberScenePage(page([post], { epoch: 2, seq: 0 }))).toBeNull();
		expect(decodeMemberScenePage(page([post], null))).toBeNull();
		expect(decodeMemberScenePage(page([], place))).toBeNull();
	});

	it('rejects a malformed HTTP success with a neutral error before returning any page', async () => {
		const request = vi
			.spyOn(globalThis, 'fetch')
			.mockResolvedValueOnce(
				Response.json(page([{ ...withheld, body: 'Do not expose this response' }]))
			);

		try {
			await expect(
				readMemberScene('57f3d95a-1b7a-4bfc-a4de-c097d8320ebd', undefined, author)
			).rejects.toThrow(/^Invalid member scene page$/);
		} finally {
			request.mockRestore();
		}
	});

	it('refuses oversized lists and extra page metadata rather than exposing it', () => {
		const places = Array.from({ length: 17 }, (_, seq) => ({
			...withheld,
			place: { epoch: 0, seq }
		}));

		expect(decodeMemberScenePage(page(places))).toBeNull();
		expect(decodeMemberScenePage({ ...page([]), world: 'hidden' })).toBeNull();
	});
});
