import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Away from './Away.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const status = { world, revision: 'original' };
const own = { did: actor, note: 'Away from home' };

afterEach(() => {
	vi.useRealTimers();
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

function backgroundTab() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));

	return () => {
		hidden.mockReturnValue(false);
		document.dispatchEvent(new Event('visibilitychange'));
	};
}

// A lost receipt may be followed by a newer edit elsewhere. Neither a retry nor clear may overwrite it blindly.
it('waits for consent, retries the exact note, then clears only the returned revision', async () => {
	const requests = replies(
		Response.json(status),
		Response.error(),
		Response.json({ world, revision: 'updated', own }),
		Response.json({ world, revision: 'cleared' })
	);

	const screen = await render(Away, { world, actor });
	const toggle = screen.getByRole('switch', { name: 'Away' });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	await toggle.click();
	await note.fill('  Travelling  ');
	await expect.element(screen.getByText(/Only current members/)).toBeVisible();
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	expect(requests).toEqual([{ world, actor, action: 'status' }]);
	await screen.getByRole('button', { name: 'Share Away status' }).click();
	await screen.getByRole('button', { name: 'Retry change' }).click();
	await expect.element(note).toHaveValue(own.note);
	expect(requests[1]).toEqual({
		...status,
		actor,
		action: 'set',
		note: 'Travelling',
		op: expect.any(String)
	});
	expect(requests[2]).toEqual(requests[1]);
	await toggle.click();
	await expect.element(note).not.toBeInTheDocument();
	expect(requests[3]).toEqual({
		world,
		actor,
		revision: 'updated',
		action: 'clear',
		op: expect.any(String)
	});
});

// A read-only World must not trap a member’s existing absence note on the roster.
it('lets an archived World member remove an Away notice without sharing a new one', async () => {
	const requests = replies(
		Response.json({ ...status, own }),
		Response.json({ world, revision: 'later' })
	);

	const screen = await render(Away, { world, actor, archived: true });
	const toggle = screen.getByRole('switch', { name: 'Away' });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });

	await expect.element(note).toHaveValue(own.note);
	await expect.element(note).toBeDisabled();
	await toggle.click();
	await expect.element(note).not.toBeInTheDocument();
	await expect.element(toggle).toBeDisabled();
	expect(requests).toEqual([
		{ world, actor, action: 'status' },
		{ ...status, actor, action: 'clear', op: expect.any(String) }
	]);
});

// An outdated revision must not silently overwrite a different note or become a retriable write.
it('preserves a conflicting draft until the author agrees to discard it', async () => {
	const requests = replies(
		Response.json({ ...status, own }),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ world, revision: 'cleared' })
	);

	const screen = await render(Away, { world, actor });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	await note.fill('Later than expected');
	await screen.getByRole('button', { name: 'Save changes' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('switch')).toBeDisabled();
	const refresh = screen.getByRole('button', { name: 'Refresh Away status' });
	vi.stubGlobal('confirm', () => false);
	await refresh.click();
	await expect.element(note).toHaveValue('Later than expected');
	expect(requests).toHaveLength(2);
	vi.stubGlobal('confirm', () => true);
	await refresh.click();
	await expect.element(screen.getByRole('switch')).toHaveAttribute('aria-checked', 'false');
	expect(requests[2]).toEqual({ world, actor, action: 'status' });
});

// A list must be requested, not fetched with the page or sent on for account lookups.
it('loads only on request, hides stale notes on denial and offers renewal only for a missing grant', async () => {
	const requests = replies(
		Response.json({ ...status, entries: [{ did: other, note: 'Travelling' }] }),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await render(Away, { world, actor, list: true });
	const show = screen.getByRole('button', { name: 'Show away players' });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	expect(requests).toHaveLength(0);
	await show.click();
	await expect.element(screen.getByText('Travelling')).toBeVisible();
	expect(requests).toEqual([{ actor, world, action: 'list' }]);
	await screen.getByRole('button', { name: 'Refresh away players' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText('Travelling')).not.toBeInTheDocument();
	await expect.element(renew).not.toBeInTheDocument();
	await show.click();
	await expect.element(renew).toBeVisible();
});

// A member can leave elsewhere without changing accounts. An indefinite note
// would otherwise stay on screen even after that member returns to this tab.
it('forgets the list when hidden and checks membership only on a new Show', async () => {
	const requests = replies(
		Response.json({ ...status, entries: [{ did: other, note: 'Travelling' }] }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(Away, { world, actor, list: true });
	const show = screen.getByRole('button', { name: 'Show away players' });
	const note = screen.getByText('Travelling');
	await show.click();
	await expect.element(note).toBeVisible();
	const resume = backgroundTab();
	expect(note.elements()).toHaveLength(0);
	resume();
	await expect.element(show).toBeEnabled();
	expect(requests).toEqual([{ actor, world, action: 'list' }]);
	await show.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(note).not.toBeInTheDocument();
});

// A response already in transit can outlive cancellation and finish while a
// fresh membership check is pending. It must not reveal notes or unlock Show.
it('ignores a late list reply after the tab reopens', async () => {
	const stale = Promise.withResolvers<Response>();
	const fresh = Promise.withResolvers<Response>();
	let signal: AbortSignal | undefined | null;
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		if (signal) return fresh.promise;
		signal = init.signal;

		return stale.promise;
	});
	const screen = await render(Away, { world, actor, list: true });
	const show = screen.getByRole('button', { name: 'Show away players' });
	await show.click();
	const resume = backgroundTab();
	expect(signal?.aborted).toBe(true);
	resume();
	await show.click();
	stale.resolve(Response.json({ ...status, entries: [{ did: other, note: 'Travelling' }] }));
	await new Promise<number>(requestAnimationFrame);
	await expect.element(show).toBeDisabled();
	await expect.element(screen.getByText('Travelling')).not.toBeInTheDocument();
	fresh.resolve(Response.json({ ...status, entries: [] }));
	await expect.element(screen.getByText('Nobody is away.')).toBeVisible();
});

// A list can stay open past several return dates. A timer per page must not
// drop the remaining entries or fetch another copy of their private notes.
it('removes notes at their own return times without refreshing the list', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] });
	const soon = Date.now() + 60_000;
	const later = Date.now() + 30 * 86_400_000;

	const entries = [
		{ ...own, until: new Date(soon).toISOString() },
		{ did: other, note: 'Travelling', until: new Date(later).toISOString() },
		{ did: 'did:plc:dddddddddddddddddddddddd', note: 'Indefinite' }
	];

	// Some of the return interval has already elapsed when the list opens.
	vi.advanceTimersByTime(50);
	const requests = replies(Response.json({ ...status, entries }));
	const screen = await render(Away, { world, actor, list: true });
	await screen.getByRole('button', { name: 'Show away players' }).click();
	await expect.element(screen.getByText(own.note)).toBeVisible();

	// Vitest can advance the fake clock while waiting for the list to render.
	for (const [note, until] of [
		[own.note, soon],
		['Travelling', later]
	] as const) {
		const row = screen.getByText(note);
		await vi.advanceTimersByTimeAsync(until - Date.now() - 1);
		expect(row.element()).toBeVisible();
		await vi.advanceTimersByTimeAsync(1);
		expect(row.elements()).toHaveLength(0);
	}

	expect(screen.getByText('Indefinite').element()).toBeVisible();
	expect(requests).toEqual([{ actor, world, action: 'list' }]);
});

// A suspended tab can resume with an unsent extension after the saved status
// expired. Replacing the editor would lose the note; sending uses a stale revision.
it('requires a refresh after expiry but keeps the draft until its author agrees', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] });
	const until = new Date(Date.now() + 1000).toISOString();

	const requests = replies(
		Response.json({ ...status, own: { ...own, until } }),
		Response.json({ ...status, revision: 'returned' })
	);

	const screen = await render(Away, { world, actor });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	const save = screen.getByRole('button', { name: 'Save changes' });
	await note.fill('Staying longer');
	await expect.element(save).toBeEnabled();
	const resume = backgroundTab();
	vi.setSystemTime(new Date(until));
	resume();
	await expect.element(save).toBeDisabled();
	await expect.element(screen.getByRole('switch')).toHaveAttribute('aria-checked', 'false');
	const refresh = screen.getByRole('button', { name: 'Refresh Away status' });
	vi.stubGlobal('confirm', () => false);
	await refresh.click();
	await expect.element(note).toHaveValue('Staying longer');
	expect(requests).toHaveLength(1);
	vi.stubGlobal('confirm', () => true);
	await refresh.click();
	await expect.element(note).not.toBeInTheDocument();
	await expect.element(screen.getByRole('switch')).toBeEnabled();
	expect(requests[1]).toEqual({ actor, world, action: 'status' });
});

// A late save must not restore the previous player's private note into a shared tab.
it.each(['motet:stale-account', 'motet:leaving-account', 'pagehide'])(
	'aborts the write and clears the editor on %s',
	async (event) => {
		replies(Response.json({ ...status, own }));
		const screen = await render(Away, { world, actor });
		const note = screen.getByRole('textbox', { name: 'Note to the table' });
		await note.fill('Delayed');
		const pending = Promise.withResolvers<Response>();
		let signal: AbortSignal | undefined | null;
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			signal = init.signal;

			return pending.promise;
		});
		await screen.getByRole('button', { name: 'Save changes' }).click();
		window.dispatchEvent(new Event(event));
		expect(signal?.aborted).toBe(true);
		pending.resolve(Response.json({ ...status, own }));
		await expect.element(note).not.toBeInTheDocument();
		await expect.element(screen.getByRole('switch')).not.toBeInTheDocument();
	}
);

function memberRequests(...responses: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', (input: string, init: RequestInit) => {
		requests.push(new Request(new URL(input, location.origin), init));

		return responses.shift() ?? Response.error();
	});

	return requests;
}

// A hidden tab can lose the write response after the tenor commits it. A status check on
// return must not resend the note, expose it in the URL or retry through public play.
it('keeps an interrupted private change off screen until access returns, then retries it unchanged', async () => {
	const stale = Promise.withResolvers<Response>();
	const current = Promise.withResolvers<Response>();

	const requests = memberRequests(
		Response.json(status),
		stale.promise,
		current.promise,
		Response.json({ ...status, revision: 'confirmed', own })
	);

	const screen = await render(Away, { world, actor, membersOnly: true });
	const toggle = screen.getByRole('switch', { name: 'Away' });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	await toggle.click();
	await note.fill(own.note);
	await screen.getByRole('button', { name: 'Share Away status' }).click();
	const first = await requests[1].json();
	const resume = backgroundTab();
	expect(note.elements()).toHaveLength(0);
	expect(requests[1].signal.aborted).toBe(true);
	resume();
	stale.resolve(Response.json({ ...status, revision: 'late', own }));
	await new Promise<number>(requestAnimationFrame);
	expect(note.elements()).toHaveLength(0);
	current.resolve(Response.json(status));
	await expect.element(note).toHaveValue(own.note);
	await expect.element(note).toBeDisabled();
	expect(requests).toHaveLength(3);
	await screen.getByRole('button', { name: 'Retry change' }).click();
	await expect.element(toggle).toBeEnabled();
	await expect.element(note).toHaveValue(own.note);
	expect(requests).toHaveLength(4);

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.memberAway`);
		expect(request.method).toBe('POST');
		expect(request.headers.get('X-Motet-Account')).toBe(actor);
		expect(request.redirect).toBe('error');
	}

	expect(await requests[2].json()).toEqual({ actor, world, action: 'status' });

	expect(first).toEqual({
		...status,
		actor,
		action: 'set',
		note: own.note,
		op: expect.any(String)
	});
	expect(await requests[3].json()).toEqual(first);
});

// A fresh membership check is not permission to overwrite an edit from another tab.
it('preserves a paused private draft on conflict but clears it on denial', async () => {
	const requests = replies(
		Response.json({ ...status, own }),
		Response.json({ ...status, revision: 'newer' }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(Away, { world, actor, membersOnly: true });
	const note = screen.getByRole('textbox', { name: 'Note to the table' });
	await note.fill('Staying longer');
	const resume = backgroundTab();
	expect(note.elements()).toHaveLength(0);
	resume();
	await expect.element(screen.getByText(/Your Away status changed/)).toBeVisible();
	await expect.element(note).toHaveValue('Staying longer');
	await expect.element(note).toBeDisabled();
	vi.stubGlobal('confirm', () => false);

	const canSignOut = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(canSignOut()).toBe(false);
	const returnAgain = backgroundTab();
	returnAgain();
	await expect.element(screen.getByText(/Only current World members/)).toBeVisible();
	await expect.element(note).not.toBeInTheDocument();
	expect(canSignOut()).toBe(true);
	const check = { actor, world, action: 'status' };
	expect(requests).toEqual([check, check, check]);
});

// A failed account check while saving must also remove other players’ notes,
// even though the list did not make the request.
it('drops the list and keeps an uncertain private edit concealed until the account returns', async () => {
	const requests = memberRequests(
		Response.json({ ...status, own }),
		Response.json({ ...status, entries: [{ did: other, note: 'Travelling' }] }),
		new Response(null, { status: 401 }),
		Response.json({ ...status, own })
	);

	const onDenied = vi.fn();
	const props = { world, actor, membersOnly: true, onDenied };
	const editor = await render(Away, props);
	const note = editor.getByRole('textbox', { name: 'Note to the table' });
	await note.fill('Staying longer');
	const list = await render(Away, { ...props, list: true });
	await list.getByRole('button', { name: 'Show away players' }).click();
	const otherNote = list.getByText('Travelling');
	await expect.element(otherNote).toBeVisible();
	await editor.getByRole('button', { name: 'Save changes' }).click();
	await expect.element(otherNote).not.toBeInTheDocument();
	await expect.element(note).not.toBeInTheDocument();
	expect(onDenied).not.toHaveBeenCalled();
	const resumeTab = backgroundTab();
	resumeTab();
	expect(requests).toHaveLength(3);
	await expect.element(editor.getByRole('button')).not.toBeInTheDocument();
	await expect.element(list.getByRole('button')).not.toBeInTheDocument();
	editor.component.resume();
	list.component.resume();
	await expect.element(note).toHaveValue('Staying longer');
	await expect.element(note).toBeDisabled();
	await expect.element(editor.getByRole('button', { name: 'Retry change' })).toBeVisible();
	await expect.element(list.getByRole('button', { name: 'Show away players' })).toBeVisible();
	await expect.element(otherNote).not.toBeInTheDocument();
	expect(requests).toHaveLength(4);
	expect(await requests[3].json()).toEqual({ actor, world, action: 'status' });
});

// A list belongs to the reader who requested it. Another account must explicitly ask again.
it('drops the private Away list on account change and never falls back to public play', async () => {
	const requests = memberRequests(
		Response.json({ ...status, entries: [{ did: other, note: 'Travelling' }] }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await render(Away, { world, actor, membersOnly: true, list: true });
	const show = screen.getByRole('button', { name: 'Show away players' });
	expect(requests).toHaveLength(0);
	await show.click();
	await expect.element(screen.getByText('Travelling')).toBeVisible();
	await screen.rerender({ actor: other });
	await expect.element(screen.getByText('Travelling')).not.toBeInTheDocument();
	expect(requests).toHaveLength(1);
	await show.click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	expect(requests).toHaveLength(2);
	expect(requests[1].headers.get('X-Motet-Account')).toBe(other);

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/xrpc/at.motet.pilot.memberAway`);
	}
});

// A valid-looking revision from another World or player must not unlock an unrelated draft.
it.each([
	{ world: other, own },
	{ world, own: { ...own, did: other } }
])('rejects misdirected Away status %#', async (reply) => {
	replies(Response.json({ ...status, ...reply }));
	const screen = await render(Away, { world, actor });
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('switch')).not.toBeInTheDocument();
});
