import { afterEach, expect, it, vi } from 'vitest';
import { memberDraft, type DraftAction } from './draft.js';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const id = crypto.randomUUID();
const revision = crypto.randomUUID();
const body = '  *Moonrise*  ';

afterEach(() => {
	vi.unstubAllGlobals();
});

// The active cookie can belong to another account. The request must pin the
// original actor and keep prose out of URLs and the load request.
it('saves exact text under a fixed account and reads without forwarding any prose', async () => {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, 'https://motet.test'), init);
		requests.push({
			input,
			actor: request.headers.get('X-Motet-Account'),
			body: await request.json()
		});

		return Response.json({ id, revision, ...(requests.length > 1 && { body }) });
	});
	const signal = new AbortController().signal;
	const saved = await memberDraft(actor, id, { action: 'save', body }, signal);
	const loaded = await memberDraft(actor, id, { action: 'get' }, signal);
	expect(saved).toEqual({ revision, body });
	expect(loaded).toEqual(saved);
	const input = '/xrpc/at.motet.pilot.memberDraft';
	expect(requests).toEqual([
		{ input, actor, body: { actor, id, action: 'save', body } },
		{ input, actor, body: { actor, id, action: 'get' } }
	]);
});

// Treating a partial get as absence could prompt a fresh save over text the writer never saw.
it('rejects a draft for another choice, incomplete versions and prose too large to post', async () => {
	for (const reply of [
		{ id: crypto.randomUUID(), revision, body },
		{ id, body },
		{ id, revision },
		{ id, revision: 'old', body },
		{ id, revision, body: '  ' },
		{ id, revision, body: '🌘'.repeat(16_384) + '!' }
	]) {
		vi.stubGlobal('fetch', async () => Response.json(reply));
		await expect(
			memberDraft(actor, id, { action: 'get' }, new AbortController().signal)
		).rejects.toThrow();
	}
});

// A get or delete reply must not disarm the leave warning for an unacknowledged save.
it('rejects a write receipt from a different action or the previous revision', async () => {
	const save: DraftAction = { action: 'save', revision, body };

	const cases: [DraftAction, object][] = [
		[save, { id }],
		[save, { id, revision }],
		[save, { id, revision: crypto.randomUUID(), body }],
		[
			{ action: 'delete', revision },
			{ id, revision }
		]
	];

	for (const [action, reply] of cases) {
		vi.stubGlobal('fetch', async () => Response.json(reply));
		await expect(memberDraft(actor, id, action, new AbortController().signal)).rejects.toThrow();
	}
});
