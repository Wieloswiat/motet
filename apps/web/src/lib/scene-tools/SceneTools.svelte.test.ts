import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import SceneTools from './SceneTools.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const player = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const world = 'did:plc:wwwwwwwwwwwwwwwwwwwwwwww';
const id = crypto.randomUUID();
const sceneCid = 'bafyreiglv5cw6xnmdk4m7gjp2fwg7t4spc6qfzy3tss7r6s6cmqj2zvy3u';
const revision = '3jzfcijpj2z2b';
const panel = 'NPCs and roll requests';

const filters = {
	revision: '1',
	words: [],
	muted: [],
	blocked: [],
	content: 'warn',
	spoilers: 'warn'
};

const roll = { count: 2, sides: 6, modifier: -3 };
const prompt = { prompt: '3jzfcijpj2z2c', target: actor, roll };
const card = { card: '3jzfcijpj2z2d', author: player, name: 'Café keeper' };
const pin = { ...card, grant: '3jzfcijpj2z2e', controller: actor };
const npc = { ...pin, cid: sceneCid };
const scene = { actor, world, scene: 'pier' };
const base = { actor, sceneCid, revision, canAssign: false, canAsk: false };
const personal = { ...base, ...scene, grants: [npc], prompts: [prompt] };

const privateScene = {
	...base,
	id,
	grants: [{ ...pin, revision: '3jzfcijpj2z2f' }],
	prompts: [prompt]
};

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A fresh key could ask twice. Sending the scene coordinates, player or
// request to a safety lookup would also disclose a members-only choice.
it('retries one exact private request, then cancels only at the returned revision', async () => {
	await page.viewport(360, 800);
	const delegate = { ...base, id, canAsk: true, players: [actor, player], grants: [], prompts: [] };

	const asked = {
		...delegate,
		prompts: [{ ...prompt, target: player }],
		revision: '3jzfcijpj2z2g'
	};

	const responses = [
		Response.json(delegate),
		Response.error(),
		Response.json(asked),
		Response.json({ error: 'Conflict' }, { status: 409 })
	];

	const calls: object[] = [];
	const checks: object[] = [];
	const sent: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		sent.push(request);
		const body = await request.json();

		if (input === '/xrpc/at.motet.pilot.moderationSafety') {
			checks.push(body);

			return Response.json(filters);
		}

		calls.push(body);

		return responses.shift() ?? Response.error();
	});

	const view = await render(SceneTools, {
		actor,
		id,
		managementOnly: true,
		playerName: () => '@birch.test'
	});

	expect(sent).toHaveLength(0);
	await view.getByRole('button', { name: panel }).click();
	await view.getByRole('combobox', { name: 'Cast player' }).selectOptions(player);
	await expect
		.element(view.getByRole('combobox', { name: 'Approved NPC' }))
		.not.toBeInTheDocument();
	const ask = view.getByRole('button', { name: 'Request roll' });
	const count = view.getByLabelText('Dice to request');
	await count.fill('2.5');
	await expect.element(ask).toBeDisabled();
	await count.fill('2');
	await view.getByLabelText('Sides per die').fill('6');
	await view.getByLabelText('Add to roll').fill('-3');
	expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
	await ask.click();
	await view.getByRole('button', { name: 'Retry same change' }).click();
	await expect.element(view.getByText('Requested roll: 2d6-3')).toBeVisible();
	await expect.element(view.getByRole('button', { name: /Use roll/ })).not.toBeInTheDocument();
	await view.getByRole('button', { name: 'Cancel request' }).click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/Refresh/);
	await expect.element(view.getByRole('combobox')).not.toBeInTheDocument();
	const change = { actor, id, target: player, sceneCid, op: expect.any(String) };
	expect(calls).toEqual([
		{ actor, id, action: 'status' },
		{ ...change, action: 'ask', roll, revision },
		calls[1],
		{ ...change, action: 'cancel', revision: asked.revision }
	]);
	expect(checks).toEqual([
		{ actor, action: 'get' },
		{ actor, action: 'get' }
	]);

	for (const request of sent) {
		expect(request.method).toBe('POST');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.cache).toBe('no-store');
		expect(new URL(request.url).search).toBe('');
	}
});

// A retry can stop at the public card lookup before the World checks its
// receipt. Only the owner can retry; a conflict cannot issue a new operation.
it('keeps a lost public loan pinned through a card conflict but clears it on denial', async () => {
	const approved = { ...card, author: actor, cid: sceneCid };

	const owner = {
		...base,
		...scene,
		canAssign: true,
		canAsk: true,
		players: [player],
		cards: [approved],
		grants: [],
		prompts: []
	};

	const conflict = () => Response.json({ error: 'Conflict' }, { status: 409 });

	const calls = replies(
		Response.json(owner),
		conflict(),
		Response.json(owner),
		Response.error(),
		conflict(),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const denied = vi.fn();

	const view = await render(SceneTools, {
		...scene,
		filters,
		managementOnly: true,
		playerName: () => '@birch.test',
		ondenied: denied
	});

	const assign = async () => {
		await view.getByRole('combobox', { name: 'Cast player' }).selectOptions(player);
		await view.getByRole('combobox', { name: 'Approved NPC' }).selectOptions(approved.card);
		await view.getByRole('button', { name: 'Assign NPC' }).click();
	};

	const retry = view.getByRole('button', { name: 'Retry same change' });
	await view.getByRole('button', { name: panel }).click();
	await assign();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/Refresh/);
	await expect.element(retry).not.toBeInTheDocument();
	await view.getByRole('button', { name: 'Refresh tools' }).click();
	await assign();
	await retry.click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/may already be saved/);
	await expect.element(retry).toBeEnabled();
	expect(calls).toHaveLength(5);
	expect(view.container.innerHTML).not.toContain(approved.name);
	await retry.click();
	await expect.poll(() => denied.mock.calls.length).toBe(1);
	await expect.element(retry).not.toBeInTheDocument();
	expect(calls[3]).toEqual({
		...scene,
		action: 'assign',
		target: player,
		card: approved.card,
		revision,
		sceneCid,
		op: expect.any(String)
	});
	expect(calls.slice(4)).toEqual([calls[3], calls[3]]);
});

// A stale owner response must not authorize another assignment. Only the
// card ID crosses the mutation boundary, not a local name or private sheet.
it('assigns a visible private card and removes the entire picker on loss of access', async () => {
	const hidden = { ...card, author: actor, revision };
	const approved = { ...hidden, card: '3jzfcijpj2z2k', name: 'Ferry captain' };

	const owner = {
		...base,
		id,
		canAssign: true,
		players: [actor, player],
		cards: [hidden, approved],
		grants: [],
		prompts: []
	};

	const calls = replies(
		Response.json(owner),
		Response.json({ ...filters, words: ['CAFÉ'] }),
		Response.json([{ did: player, handle: 'birch.test' }]),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const denied = vi.fn();
	const view = await render(SceneTools, { actor, id, managementOnly: true, ondenied: denied });
	await view.getByRole('button', { name: panel }).click();
	const cast = view.getByRole('combobox', { name: 'Cast player' });
	await expect.element(cast).toHaveTextContent('@birch.test');
	await cast.selectOptions(player);
	const picker = view.getByRole('combobox', { name: 'Approved NPC' });
	await expect.element(picker).not.toHaveTextContent(hidden.name);
	await picker.selectOptions(approved.card);
	await view.getByRole('button', { name: 'Assign NPC' }).click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	expect(denied).toHaveBeenCalledOnce();
	expect(view.container.innerHTML).not.toContain(approved.name);
	expect(view.container.innerHTML).not.toContain(player);
	expect(calls[3]).toEqual({
		actor,
		id,
		action: 'assign',
		target: player,
		card: approved.card,
		revision,
		sceneCid,
		op: expect.any(String)
	});
});

// Identical names and dice can mask a new grant and a new prompt. Never
// silently select their successors or let a stale decline spend one.
it('requires fresh choices after replacement and pins a decline to the visible prompt', async () => {
	const next = { ...prompt, prompt: '3jzfcijpj2z2h' };

	const newer = {
		...personal,
		grants: [{ ...npc, grant: '3jzfcijpj2z2i' }],
		prompts: [next],
		revision: '3jzfcijpj2z2j'
	};

	const calls = replies(
		Response.json(personal),
		Response.json(newer),
		Response.json({ ...newer, prompts: [] })
	);

	const onnpc = vi.fn();
	const onprompt = vi.fn();
	const view = await render(SceneTools, { ...scene, ic: false, onnpc, onprompt, filters });
	await view.getByRole('button', { name: panel }).click();
	const speaker = view.getByRole('button', { name: `Use NPC: ${npc.name}` });
	await expect.element(speaker).toBeDisabled();
	expect(onnpc).not.toHaveBeenCalled();
	expect(onprompt).not.toHaveBeenCalled();
	await view.rerender({ ic: true });
	await speaker.click();
	await view.getByRole('button', { name: 'Use roll: 2d6-3' }).click();
	expect(onnpc).toHaveBeenCalledWith(npc);
	expect(onprompt).toHaveBeenCalledWith(prompt);
	await view.rerender({ npc, prompt });
	await view.getByRole('button', { name: 'Refresh tools' }).click();
	await expect.poll(() => onnpc.mock.lastCall).toEqual([undefined, true]);
	expect(onprompt.mock.lastCall).toEqual([undefined, true]);
	await view.rerender({ npc: undefined, prompt: undefined });
	await view.getByRole('button', { name: 'Decline request' }).click();
	await expect.element(speaker).toBeEnabled();
	await expect.element(view.getByRole('button', { name: /Use roll/ })).not.toBeInTheDocument();
	expect(calls[2]).toEqual({
		...scene,
		sceneCid,
		revision: newer.revision,
		action: 'decline',
		prompt: next.prompt,
		op: expect.any(String)
	});
});

// A name can match a muted word only after normalization. A response for
// another actor, selection or controller must not expose even a roll.
it('filters private names in the browser and rejects mismatched replies before rendering', async () => {
	const calls = replies(
		Response.json(privateScene),
		Response.json({ ...filters, words: ['CAFÉ'] }),
		Response.json({ ...privateScene, actor: player }),
		Response.json({ ...privateScene, id: crypto.randomUUID() }),
		Response.json({ ...privateScene, prompts: [{ ...prompt, target: player }] })
	);

	const view = await render(SceneTools, { actor, id, ic: true });
	await view.getByRole('button', { name: panel }).click();
	const answer = view.getByRole('button', { name: /Use roll/ });
	await expect.element(answer).toBeEnabled();
	expect(view.container.textContent).not.toContain(card.name);

	for (let i = 0; i < 3; i++) {
		await view.getByRole('button', { name: 'Refresh tools' }).click();
		await expect.element(view.getByRole('alert')).toBeVisible();
		await expect.element(answer).not.toBeInTheDocument();
		expect(view.container.textContent).not.toContain(card.name);
	}

	expect(calls).toHaveLength(5);
});

// If a late safety read can reopen a hidden panel, a new tab owner could
// see the previous player's unpublished assignment or send their answer.
it.each(['account', 'visibility'])(
	'clears private choices on %s change and ignores a late safety result on return',
	async (change) => {
		const late = Promise.withResolvers<Response>();

		const reads = [
			Response.json(privateScene),
			Response.json(filters),
			Response.json(privateScene),
			late.promise
		];

		vi.stubGlobal('fetch', async () => reads.shift());
		const onprompt = vi.fn();
		const view = await render(SceneTools, { actor, id, ic: true, onprompt });
		const open = view.getByRole('button', { name: panel });
		await open.click();
		await view.getByRole('button', { name: /Use roll/ }).click();
		await view.rerender({ prompt });
		await view.getByRole('button', { name: 'Refresh tools' }).click();
		await expect.poll(() => reads.length).toBe(0);

		if (change === 'account') window.dispatchEvent(new Event('motet:changing-account'));
		else {
			const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
			document.dispatchEvent(new Event('visibilitychange'));
			hidden.mockRestore();
		}

		expect(onprompt.mock.lastCall).toEqual([undefined, true]);
		notifyAccounts([{ did: actor, handle: 'alice.test' }]);
		late.resolve(Response.json(filters));
		await expect.element(open).toBeEnabled();
		expect(view.container.innerHTML).not.toContain(card.name);
		await expect.element(view.getByRole('button', { name: /Use roll/ })).not.toBeInTheDocument();
	}
);
