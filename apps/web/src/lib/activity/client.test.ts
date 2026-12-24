import { afterEach, expect, it, vi } from 'vitest';
import { listActivity } from './client.js';

const actor = 'did:plc:reader';
const signal = new AbortController().signal;
const mark = '\uFEFF';

const turn = {
	kind: 'turn',
	world: 'did:plc:north',
	worldName: 'Harbour',
	scene: 'dusk',
	sceneCid: 'bafyreigmevztmbi5iapm3xwsh4tfph7k5ld7mxgstvbpfx6nrql5xwhama',
	title: 'Café at dusk',
	dueAt: '2027-01-03T08:00:00Z'
};

const invite = { kind: 'invited', world: 'did:plc:unnamed', worldName: mark };

function reply(...items: object[]) {
	vi.stubGlobal('fetch', async () => Response.json({ actor, items, cursor: 'next' }));

	return listActivity(actor, signal);
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// The server accepts U+FEFF as text, but trim() removes it. Rejecting the page would let
// one World's name or scene title hide every other turn and the continuation.
it('keeps other activity and the cursor when a name or title is blank only in JavaScript', async () => {
	const page = await reply({ ...turn, title: mark }, turn, invite);
	expect(page.cursor).toBe('next');
	expect(page.items.map(({ kind, name, title }) => ({ kind, name, title }))).toEqual([
		{ kind: 'turn', name: 'Harbour', title: turn.title },
		{ kind: 'invited', name: 'World …nnamed', title: undefined }
	]);
});

// Skipping a blank turn before checking the rest of it would hide a malformed or expanded reply.
it('still rejects the whole page for an invalid row, even when its title is blank', async () => {
	const blank = { ...turn, title: mark };

	for (const bad of [
		{ ...blank, note: 'private' },
		{ ...blank, dueAt: undefined },
		{ ...blank, scene: 4 },
		{ ...blank, updatedAt: turn.dueAt },
		{ ...blank, worldName: `${mark}\n` },
		{ ...turn, title: undefined },
		{ ...turn, title: 4 },
		{ ...turn, title: '' },
		{ ...turn, title: ' ' },
		{ ...turn, title: `${mark}\u0000` },
		{ ...turn, title: mark.repeat(401) },
		{ ...invite, worldName: '' },
		{ ...invite, worldName: mark.repeat(214) },
		{ ...invite, title: mark }
	])
		await expect(reply(turn, bad)).rejects.toThrow('Invalid activity');
});
