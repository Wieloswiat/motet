import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import MemberCharacters from '#lib/member-play/MemberCharacters.svelte';
import ReviewDesk from './ReviewDesk.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const author = 'did:plc:cccccccccccccccccccccccc';
const id = '3jzfcijpj2z2a';
const revision = '3jzfcijpj2z2b';
const version = '3jzfcijpj2z2c';
const pin = { author, id, revision };
const sheet = { world, actor, entries: [{ ...pin, name: 'Birch', summary: 'A quiet harbor' }] };

const table = {
	world,
	actor,
	archived: false,
	owner: false,
	reviewer: true,
	enabled: true,
	membersOnly: true,
	version,
	entries: [{ ...pin, status: 'pending' }]
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A retry after a lost reply must not approve a different version or use a new
// operation key even if somebody else changed the queue while we waited.
it('pins the public version and original operation until the author resolves a lost receipt', async () => {
	const card = { author: actor, id, cid: 'edited' };

	const old = {
		...table,
		membersOnly: false,
		reviewer: false,
		entries: [{ ...card, cid: 'original', status: 'approved' }]
	};

	const fresh = { ...old, version: '3jzfcijpj2z2d', entries: [{ ...card, status: 'pending' }] };

	const requests = replies(
		Response.json(old),
		Response.error(),
		Response.json(fresh),
		Response.json(fresh)
	);

	const screen = await render(ReviewDesk, { actor, world, members: false, card });
	const check = screen.getByRole('button', { name: 'Check character approval' });
	await check.click();
	await expect.element(screen.getByText('Approved · Previous version')).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Retire character' }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Request approval' }).click();
	await expect.element(screen.getByText(/may already be saved/)).toBeVisible();
	await check.click();
	await screen.getByRole('button', { name: 'Retry same change' }).click();
	await expect.element(screen.getByText('Awaiting approval')).toBeVisible();
	expect(requests[1]).toEqual({
		...card,
		world,
		actor,
		membersOnly: false,
		action: 'request',
		version,
		op: expect.any(String)
	});
	expect(requests[3]).toEqual(requests[1]);
});

// The sheet and the reviewer grant can change independently. A completed
// sheet read alone must not make either a new version or a lost role usable.
it('never presents a private sheet to a former reviewer or substitutes a newer revision', async () => {
	const requests = replies(
		Response.json(table),
		Response.json({ ...sheet, entries: [{ ...sheet.entries[0], revision: version }] }),
		Response.json(table),
		Response.json(table),
		Response.json(sheet),
		Response.json({ ...table, reviewer: false, entries: [] })
	);

	const screen = await render(ReviewDesk, { actor, world, members: true });
	const open = screen.getByRole('button', { name: /Read card/ });
	await screen.getByRole('button', { name: 'Review characters' }).click();
	await open.click();
	await expect.element(screen.getByText(/This character changed/)).toBeVisible();
	await expect.element(screen.getByText('Birch')).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Back to requests' }).click();
	await open.click();
	await expect.element(screen.getByText(/confirm your access/)).toBeVisible();
	await expect.element(screen.getByText('Birch')).not.toBeInTheDocument();
	await expect.element(screen.getByText(author)).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Approve this version' }))
		.not.toBeInTheDocument();
	expect(requests[1]).toEqual({ actor, world, action: 'get', id });
});

// Private references must not travel in a URL. An account switch during
// review must clear both the private sheet and the pending applicant's DID.
it('reviews a members-only sheet by body under the active account and clears it on a switch', async () => {
	const sent: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		sent.push(request);

		return Response.json(request.url.endsWith('.memberCharacters') ? sheet : table);
	});
	const screen = await render(ReviewDesk, { actor, world, members: true });
	await screen.getByRole('button', { name: 'Review characters' }).click();
	await screen.getByRole('button', { name: /Read card/ }).click();
	await expect.element(screen.getByText('A quiet harbor')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Approve this version' })).toBeEnabled();
	window.dispatchEvent(new Event('motet:changing-account'));
	await expect.element(screen.getByText('A quiet harbor')).not.toBeInTheDocument();
	await expect.element(screen.getByText(author)).not.toBeInTheDocument();

	for (const request of sent) {
		expect(request.method).toBe('POST');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(new URL(request.url).search).toBe('');
	}
});

// Reusing the standalone public sheet would leak muted prose or let a GM
// approve unseen text. Keep both review buttons behind the reader's warning.
it('requires revealing muted public prose before deciding on its exact version', async () => {
	const target = { author, id, cid: 'listed' };
	const queue = { ...table, membersOnly: false, entries: [{ ...target, status: 'pending' }] };

	const card = {
		name: 'Birch',
		summary: 'A quiet harbor',
		uri: `at://${author}/at.motet.pilot.character/${id}`,
		rkey: id,
		cid: target.cid
	};

	const filters = {
		revision: '1',
		words: ['harbor'],
		muted: [],
		blocked: [],
		content: 'warn',
		spoilers: 'hide'
	};

	const decisions: object[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('getPublicCharacter')) return Response.json(card);

		if (url.includes('moderationSafety')) return Response.json(filters);
		const request = new Request(new URL(url, location.origin), init);
		const body = await request.json();

		if (body.action === 'list') return Response.json(queue);
		decisions.push(body);

		return Response.json({ ...queue, entries: [{ ...target, status: 'approved' }] });
	});
	const screen = await render(ReviewDesk, { actor, world, members: false });
	await screen.getByRole('button', { name: 'Review characters' }).click();
	await screen.getByRole('button', { name: /Read card/ }).click();
	const show = screen.getByRole('button', { name: 'Show' });
	const approve = screen.getByRole('button', { name: 'Approve this version' });
	await expect.element(show).toBeVisible();
	await expect.element(approve).not.toBeInTheDocument();
	await show.click();
	await expect.element(screen.getByText('A quiet harbor')).toBeVisible();
	await approve.click();
	await expect.element(screen.getByRole('button', { name: /Approved/ })).toBeVisible();
	expect(decisions).toEqual([
		{
			...target,
			actor,
			world,
			action: 'approve',
			version,
			membersOnly: false,
			op: expect.any(String)
		}
	]);
});

// A refusal while checking a decision also puts the surrounding private sheet
// in doubt. Leaving it rendered would disclose it to a removed member.
it('conceals the entire private sheet on a refused approval change', async () => {
	const request = { ...table, actor: author, reviewer: false, entries: [] };
	const card = { ...sheet, actor: author };
	replies(
		Response.json(card),
		Response.json(card),
		Response.json(request),
		new Response(null, { status: 403 })
	);

	const screen = await render(MemberCharacters, {
		player: { did: author, handle: 'player.test' },
		world,
		onback: () => undefined
	});

	await screen.getByRole('button', { name: /Birch/ }).click();
	await screen.getByRole('button', { name: 'Check character approval' }).click();
	await expect.element(screen.getByText('A quiet harbor')).toBeVisible();
	await screen.getByRole('button', { name: 'Request approval' }).click();
	await expect
		.element(screen.getByRole('button', { name: 'Check character access' }))
		.toBeVisible();
	await expect.element(screen.getByText('A quiet harbor')).not.toBeInTheDocument();
	await expect.element(screen.getByText('Not submitted')).not.toBeInTheDocument();
});

// Only the owner can change review policy. A refresh after archival must
// remove this control even if the player is still the owner.
it('enables character approval only under a current, writable owner grant', async () => {
	const disabled = { ...table, enabled: false, entries: [] };

	const requests = replies(
		Response.json(disabled),
		Response.json({ ...disabled, owner: true }),
		Response.json({ ...table, owner: true, archived: true })
	);

	const screen = await render(ReviewDesk, { actor, world, members: true });
	await screen.getByRole('button', { name: 'Review characters' }).click();
	const enable = screen.getByRole('button', { name: 'Require approval' });
	await expect.element(screen.getByText('Approval is off')).toBeVisible();
	await expect.element(enable).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh approvals' }).click();
	await enable.click();
	await expect.element(screen.getByText('This World is archived.')).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Turn off approval' }))
		.not.toBeInTheDocument();
	expect(requests[2]).toEqual({
		actor,
		world,
		membersOnly: true,
		action: 'enable',
		version,
		op: expect.any(String)
	});
});
