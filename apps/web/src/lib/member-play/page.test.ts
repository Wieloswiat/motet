import { describe, expect, it, vi } from 'vitest';
import { readMemberScene } from './api.js';
import { decodeMemberScenePage, type JsonValue } from './page.js';

const title = 'A quiet scene';
const place = { epoch: 1, seq: 2 };
const post = { kind: 'post', place, body: 'Same text', register: 'in-character' };
const withheld = { kind: 'withheld', place };

function page(places: JsonValue[], next?: JsonValue) {
	return next === undefined ? { title, places } : { title, places, next };
}

describe('decodeMemberScenePage', () => {
	it('preserves identical bodies at distinct places and permits text-free places', () => {
		const second = { ...post, place: { epoch: 1, seq: 3 } };
		const last = { ...withheld, place: { epoch: 2, seq: 0 } };
		const input = page([post, second, last], last.place);
		expect(decodeMemberScenePage(input)).toEqual(input);
		expect(decodeMemberScenePage(page([]))).toEqual({ title, places: [] });
	});

	it('refuses the whole page if a withheld place carries content or identifiers', () => {
		const late = { ...withheld, place: { epoch: 1, seq: 3 } };

		for (const extra of [
			{ body: 'Do not render' },
			{ register: 'in-character' },
			{ uri: 'hidden' }
		]) {
			expect(decodeMemberScenePage(page([post, { ...late, ...extra }]))).toBeNull();
		}
	});

	it('requires recognized kinds and registers for admitted bodies', () => {
		for (const invalid of [
			{ ...post, kind: 'unknown' },
			{ ...post, register: 'unknown' },
			{ ...post, body: 42 },
			{ ...post, cid: 'hidden' }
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
			await expect(readMemberScene('57f3d95a-1b7a-4bfc-a4de-c097d8320ebd')).rejects.toThrow(
				/^Invalid member scene page$/
			);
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
