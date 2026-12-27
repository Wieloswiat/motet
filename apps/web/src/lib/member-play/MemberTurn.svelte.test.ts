import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import { opening } from './attempt.js';
import MemberSceneOpen from './MemberSceneOpen.svelte';
import MemberTurn from './MemberTurn.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const player = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const guest = 'did:plc:cccccccccccccccccccccccc';
const world = 'did:plc:wwwwwwwwwwwwwwwwwwwwwwww';
const id = crypto.randomUUID();

const turn = {
	id,
	days: 7,
	sceneCid: 'bafyreiglv5cw6xnmdk4m7gjp2fwg7t4spc6qfzy3tss7r6s6cmqj2zvy3u',
	revision: 'private-revision',
	canAssign: false,
	canPass: true,
	current: actor,
	dueAt: '2027-01-03T20:00:00Z'
};

afterEach(() => {
	vi.unstubAllGlobals();
	opening.write(actor, null);
});

// Sorting the cast or sending the opener twice changes the first handoff. A
// previously selected pace must not start turns when the final choice is Free.
it('stages the reviewed cast order and never shares the title as a label on edits', async () => {
	const requests = replies(
		Response.json({ attempt: crypto.randomUUID() }),
		Response.json({ attempt: crypto.randomUUID() })
	);

	const screen = await render(MemberSceneOpen, { actor, world, onrecheck: async () => {} });
	const title = 'The footbridge';
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await screen.getByRole('radio', { name: 'In order' }).click();
	await screen.getByRole('radio', { name: 'Two weeks' }).click();

	for (const did of [player, guest]) {
		await screen.getByRole('combobox', { name: 'Cast members (optional)' }).fill(did);
		await screen.getByRole('button', { name: 'Add to cast' }).click();
	}

	const move = screen.getByRole('button', { name: `Move ${guest} up` });
	await move.click();
	await expect.element(move).toBeDisabled();
	const review = screen.getByRole('button', { name: 'Review scene' });
	await review.click();
	await expect.element(screen.getByText(/14 days per turn/)).toBeVisible();
	await screen.getByRole('button', { name: 'Edit scene' }).click();
	await screen.getByRole('radio', { name: 'Free' }).click();
	await review.click();
	await expect.element(screen.getByText('Free posting')).toBeVisible();
	const details = { action: 'stage', world, title, cast: [guest, player] };
	expect(requests).toEqual([{ ...details, turnDays: 14 }, details]);
});

// An unsupported host could otherwise cause an implicit downgrade, or a fresh
// opening even when the first reply went missing after committing the scene.
it('keeps an uncertain ordered opening pinned even if the retry refuses turns', async () => {
	const attempt = crypto.randomUUID();

	const requests = replies(
		Response.json({ attempt }),
		Response.error(),
		Response.json({ error: 'NotSupported' }, { status: 501 })
	);

	const screen = await render(MemberSceneOpen, { actor, world, onrecheck: async () => {} });
	const title = 'Beneath the ice';
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await screen.getByRole('radio', { name: 'In order' }).click();
	await screen.getByRole('radio', { name: '3 days' }).click();
	await screen.getByRole('button', { name: 'Review scene' }).click();
	await screen.getByRole('button', { name: 'Open scene', exact: true }).click();
	const retry = screen.getByRole('button', { name: 'Retry the same opening' });
	await retry.click();
	await expect.element(retry).toBeEnabled();
	await expect.element(screen.getByRole('button', { name: /edit scene/i })).not.toBeInTheDocument();
	expect(opening.read(actor)).toBe(attempt);
	expect(requests).toEqual([
		{ action: 'stage', world, title, cast: [], turnDays: 3 },
		{ attempt },
		{ attempt }
	]);
});

// A fresh pass could skip a second turn. A stale assignment must not use the
// previous revision, include World coordinates, or replay across a conflict.
it('retries one exact pass and assigns only against the newly displayed turn', async () => {
	const second = {
		...turn,
		revision: 'next',
		current: player,
		canPass: false,
		canAssign: true,
		eligible: [player, actor]
	};

	const requests: object[] = [];

	const responses = [
		Response.json(turn),
		Response.error(),
		Response.json(second),
		Response.json({ error: 'Conflict' }, { status: 409 })
	];

	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		const body = await request.json();
		requests.push({ input, actor: request.headers.get('X-Motet-Account'), body });

		if (input === '/oauth/players') return Response.json([{ did: player, handle: 'birch.test' }]);

		return responses.shift() ?? Response.error();
	});
	const screen = await render(MemberTurn, { actor, id });
	await screen.getByRole('button', { name: 'Pass this turn' }).click();
	const retry = screen.getByRole('button', { name: 'Retry turn change' });
	await retry.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('@birch.test');
	await expect
		.element(screen.getByRole('button', { name: 'Pass this turn' }))
		.not.toBeInTheDocument();
	await screen.getByRole('combobox', { name: 'Assign turn to' }).selectOptions(actor);
	await screen.getByRole('button', { name: 'Assign turn', exact: true }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/turn changed/);
	await expect.element(retry).not.toBeInTheDocument();
	await expect.element(screen.getByRole('combobox')).not.toBeInTheDocument();
	const rpc = { input: '/xrpc/at.motet.pilot.memberTurn', actor };
	const change = { actor, id, op: expect.any(String), swapRecord: turn.sceneCid };
	expect(requests).toEqual([
		{ ...rpc, body: { actor, id, action: 'status' } },
		{ ...rpc, body: { ...change, action: 'pass', revision: turn.revision } },
		requests[1],
		{ input: '/oauth/players', actor, body: { action: 'labels', dids: [player] } },
		{ ...rpc, body: { ...change, action: 'assign', revision: second.revision, target: actor } }
	]);
	const saved = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

	for (const value of [id, player, turn.sceneCid, turn.revision])
		expect(saved).not.toContain(value);
});

// Another tab can end access while a player is considering a pass. A missing
// turn scope, unlike a revoked scene, must not dismiss an approved reader.
it.each(['OAuthSessionRequired', 'ConsentRequired', 'NotSupported'])(
	'removes controls on %s and distinguishes renewal from lost scene access',
	async (error) => {
		replies(Response.json(turn), Response.json({ error }, { status: 403 }));
		const onDenied = vi.fn();
		const screen = await render(MemberTurn, { actor, id, onDenied });
		await screen.getByRole('button', { name: 'Refresh turn' }).click();
		await expect
			.element(screen.getByRole('button', { name: 'Pass this turn' }))
			.not.toBeInTheDocument();
		const renew = screen.getByRole('button', { name: 'Update permissions' });

		if (error === 'OAuthSessionRequired') {
			await expect.element(renew).toBeVisible();
			expect(onDenied).not.toHaveBeenCalled();
		} else {
			await expect.poll(() => onDenied.mock.calls.length).toBe(1);
			await expect.element(renew).not.toBeInTheDocument();
		}
	}
);

// Only losing the scene leaves the draft visible for copying. A failed account
// check must instead tell the whole page to hide, even without an XRPC body.
it.each([401, 403])(
	'conceals the writer’s session on a stale turn request (%i)',
	async (status) => {
		const refused =
			status === 401
				? new Response(null, { status })
				: Response.json({ error: 'AuthRequired' }, { status });

		replies(Response.json(turn), refused);
		const onDenied = vi.fn();
		const screen = await render(MemberTurn, { actor, id, onDenied });
		const lost = vi.fn();
		window.addEventListener('motet:stale-account', lost, { once: true });
		await screen.getByRole('button', { name: 'Refresh turn' }).click();
		await expect.poll(() => lost.mock.calls.length).toBe(1);
		expect(onDenied).not.toHaveBeenCalled();
		await expect
			.element(screen.getByRole('button', { name: 'Pass this turn' }))
			.not.toBeInTheDocument();
	}
);

// The current player does not get to pass a frozen turn, even when the reader
// opened before the archive and the refresh still names that player.
it('retires changes on archive and never accepts a different scene’s turn', async () => {
	const onArchive = vi.fn();

	const requests = replies(
		Response.json({ ...turn, id: crypto.randomUUID() }),
		Response.json({ ...turn, archived: true, canPass: false })
	);

	const screen = await render(MemberTurn, { actor, id, onArchive });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	const pass = screen.getByRole('button', { name: 'Pass this turn' });
	await expect.element(pass).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh turn' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Last turn');
	await expect.element(pass).not.toBeInTheDocument();
	expect(onArchive).toHaveBeenCalledOnce();
	expect(requests).toEqual([
		{ actor, id, action: 'status' },
		{ actor, id, action: 'status' }
	]);
});

// A hidden select or a live region can still retain the cast after the account changes.
it.each(['account', 'visibility'])(
	'clears the private turn from the DOM immediately on %s change',
	async (change) => {
		const requests = replies(
			Response.json({
				...turn,
				current: player,
				canPass: false,
				canAssign: true,
				eligible: [player, actor]
			}),
			Response.json([{ did: player, handle: 'birch.test' }])
		);

		const screen = await render(MemberTurn, { actor, id });
		await expect.element(screen.getByRole('status')).toHaveTextContent('@birch.test');
		await screen.getByRole('combobox').selectOptions(player);

		if (change === 'account') await screen.rerender({ actor: guest });
		else {
			const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
			document.dispatchEvent(new Event('visibilitychange'));
			hidden.mockRestore();
		}

		for (const value of [player, 'birch.test', turn.dueAt])
			expect(document.body.innerHTML).not.toContain(value);
		expect(requests).toHaveLength(2);
	}
);
