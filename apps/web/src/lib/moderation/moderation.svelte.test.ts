import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Moderation from '../../routes/settings/Moderation.svelte';
import MemberSceneThread from '../member-play/MemberSceneThread.svelte';
import ReportDialog from './ReportDialog.svelte';
import Reports from './Reports.svelte';
import SafetyPanel from './SafetyPanel.svelte';
import { measureNote } from './api.js';
import { visibility } from './reading.js';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const subject = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const reporter = 'did:plc:cccccccccccccccccccccccc';
const post = { uri: `at://${subject}/at.motet.pilot.post/3lmw35fjjxx2j`, cid: 'bafyversion' };

const report = {
	...post,
	id: '12345678-9abc-4def-8123-456789abcdef',
	subject,
	reason: 'rules',
	status: 'open',
	createdAt: '2026-03-16T00:00:00Z'
};

const safety = {
	revision: 'first',
	content: 'show',
	spoilers: 'hide',
	words: ['spiders'],
	muted: [subject],
	blocked: []
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A dropped reply must not send a second report, include the excerpt or pick a World recipient.
it('requires operator disclosure and retries only the pinned public post on a phone', async () => {
	await page.viewport(375, 780);

	const requests = replies(
		Response.error(),
		Response.json({ reports: [report] }),
		Response.json(safety)
	);

	const screen = await render(ReportDialog, {
		actor,
		subject,
		post: { ...post, excerpt: 'Local context' }
	});

	const trigger = screen.getByRole('button', { name: 'Report post' });
	trigger.element().focus();
	await userEvent.keyboard('{Enter}');
	const dialog = screen.getByRole('dialog', { name: 'Report this post' });
	await dialog.getByRole('radio', { name: /rules/ }).click();
	const send = dialog.getByRole('button', { name: 'Send report' });
	await expect.element(send).toBeDisabled();
	await expect.element(dialog).toHaveTextContent(actor);
	await expect.element(dialog).toHaveTextContent(subject);
	const note = dialog.getByRole('textbox', { name: 'Anything to add?' });
	await note.fill('Outside the rules.');
	await dialog.getByRole('checkbox', { name: 'Send only to Motet moderation' }).click();
	expect(requests).toEqual([]);
	const panel = dialog.element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	await send.click();
	await expect.element(note).toBeDisabled();
	await dialog.getByRole('button', { name: 'Retry report' }).click();
	await expect.element(screen.getByRole('button', { name: 'Unmute' })).toBeVisible();
	expect(requests).toEqual([
		{
			actor,
			action: 'report',
			subject,
			...post,
			reason: 'rules',
			recipient: 'motet',
			op: expect.any(String),
			note: 'Outside the rules.'
		},
		requests[0],
		{ actor, action: 'get' }
	]);
	await userEvent.keyboard('{Escape}');
	await expect.element(trigger).toHaveFocus();
});

// Missing pins also describe an account report. Never confirm the wrong case or
// reuse the original excerpt once the post is no longer public.
it('accepts a hidden post receipt only for the same operation with both pins withheld', async () => {
	const hidden = { ...report, uri: undefined, cid: undefined };
	const requests: string[] = [];
	const accounts: (string | null)[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input.endsWith('moderationSafety')) return Response.json(safety);
		const request = new Request(new URL(input, location.origin), init);
		accounts.push(request.headers.get('X-Motet-Account'));
		requests.push(await request.text());
		const { op } = JSON.parse(requests[0]);

		switch (requests.length) {
			case 1:
				return Response.json({ reports: [hidden] });
			case 2:
				return Response.json({ op: crypto.randomUUID(), reports: [hidden] });
			case 3:
				return Response.json({ op, reports: [{ ...hidden, cid: post.cid }] });
			case 4:
				return Response.json({ op, reports: [{ ...report, cid: 'another' }] });
			default:
				return Response.json({ op, reports: [hidden] });
		}
	});

	const screen = await render(ReportDialog, {
		actor,
		subject,
		post: { ...post, excerpt: 'Original excerpt' }
	});

	await screen.getByRole('button', { name: 'Report post' }).click();
	await screen.getByRole('radio', { name: /rules/ }).click();
	await screen.getByRole('checkbox', { name: 'Send only to Motet moderation' }).click();
	await screen.getByRole('textbox').fill('Review this version');
	await screen.getByRole('button', { name: 'Send report' }).click();

	for (let i = 0; i < 4; i++) await screen.getByRole('button', { name: 'Retry report' }).click();

	const sent = screen.getByRole('dialog', { name: 'Report sent' });
	await expect.element(sent).toBeVisible();
	expect(sent.element().textContent).not.toMatch(/Original excerpt|bafyversion|at:\/\//);
	expect(accounts).toEqual(Array(5).fill(actor));
	expect(requests).toEqual(Array(5).fill(requests[0]));
});

// Emoji and accents make the byte, grapheme and UTF-16 limits disagree.
it('accepts 2,000 graphemes and 8,000 bytes independently, but never one more', () => {
	const combined = 'e\u0301\u0308'.repeat(1600);
	expect(measureNote(combined).error).toBeUndefined();
	expect(measureNote(combined + 'a').error).toBeTruthy();
	expect(measureNote('🫧'.repeat(2000)).error).toBeUndefined();
	expect(measureNote('x'.repeat(2001)).error).toBeTruthy();
	expect(measureNote('A\r\nB\tC').error).toBeUndefined();
	expect(measureNote('A\u0007B').error).toBeTruthy();
});

// Closing an account report on a stale tab must discard private text without submitting it.
it('never offers post-only reasons on an account and clears an unsent note on switch', async () => {
	const requests = replies();
	const screen = await render(ReportDialog, { actor, subject });
	await screen.getByRole('button', { name: 'Report account' }).click();
	await expect.element(screen.getByRole('radio', { name: /rules/ })).not.toBeInTheDocument();
	await screen.getByRole('radio', { name: /danger/ }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await screen.getByRole('textbox').fill('Sensitive note');
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
	expect(requests).toEqual([]);
});

// A previous safety revision must never overwrite edits from another tab.
it('changes only the selected account and reloads a conflicting word edit without replay', async () => {
	const updated = { ...safety, revision: 'second', muted: [] };

	const requests = replies(
		Response.json(safety),
		Response.json(updated),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json({ ...updated, words: ['fog'] })
	);

	const screen = await render(SafetyPanel, { actor });
	await screen.getByRole('button', { name: `Unmute ${subject}` }).click();
	await screen.getByRole('textbox', { name: 'Muted words' }).fill('water');
	await userEvent.keyboard('{Enter}');
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await screen.getByRole('button', { name: 'Reload safety settings' }).click();
	await expect.element(screen.getByRole('button', { name: 'Remove fog' })).toBeVisible();
	expect(requests).toEqual([
		{ action: 'get', actor },
		{ action: 'unmute', actor, subject, revision: 'first' },
		{
			action: 'save',
			actor,
			revision: 'second',
			words: ['spiders', 'water'],
			content: 'show',
			spoilers: 'hide'
		},
		{ action: 'get', actor }
	]);
});

function privatePage(body: string, seq: number) {
	return {
		title: 'Private scene',
		places: [
			{
				kind: 'post' as const,
				author: subject,
				register: 'in-character' as const,
				place: { epoch: 1, seq },
				body
			}
		]
	};
}

const thread = {
	actor,
	scene: privatePage('First passage', 0),
	laterPage: false,
	busy: false,
	onback: vi.fn(),
	onpage: vi.fn(async () => {})
};

// A report can keep its own dialog open, but must notify other tabs without sharing
// the reader, muted words or blocked account. Their readers must check independently.
it('sends only an invalidation and closes a previously visible post on a remote block', async () => {
	const remote = new BroadcastChannel('motet:safety');
	const messages: unknown[] = [];
	remote.onmessage = ({ data }) => messages.push(data);
	const pending = Promise.withResolvers<Response>();
	const allowed = { ...safety, muted: [] };
	const blocked = { ...allowed, revision: 'second', blocked: [subject] };
	let changed = false;
	let available = false;

	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input === '/oauth/players') return Response.json([]);
		const request = JSON.parse(String(init.body));

		if (request.action === 'block') {
			changed = true;

			return Response.json(blocked);
		}

		if (!changed) return Response.json(allowed);

		return available ? Response.json(blocked) : pending.promise;
	});

	try {
		const reader = await render(MemberSceneThread, thread);
		const first = reader.getByText('First passage');
		await expect.element(first).toBeVisible();
		const panel = await render(SafetyPanel, { actor, subject, deferRefresh: true });
		await panel.getByRole('button', { name: 'Block', exact: true }).click();
		await expect.poll(() => messages).toEqual(['changed']);
		await expect.element(first).toBeVisible();
		remote.postMessage(messages[0]);
		await expect.element(reader.getByText('Checking safety settings…')).toBeVisible();
		await expect.element(first).not.toBeInTheDocument();
		pending.resolve(Response.json({ ...allowed, revision: {} }));
		await expect.element(reader.getByRole('alert')).toBeVisible();
		await expect.element(first).not.toBeInTheDocument();
		available = true;
		await reader.getByRole('button', { name: 'Try again' }).click();
		await expect.element(reader.getByText('Hidden by safety settings')).toBeVisible();
		await expect.element(first).not.toBeInTheDocument();
	} finally {
		remote.close();
	}
});

// Another device can change a block without delivering a tab event. Reusing the
// previous page's settings would expose the next passage before the check finished.
it('never renders a new private page under the last page’s filters or a late response', async () => {
	const pageCheck = Promise.withResolvers<Response>();
	const stale = Promise.withResolvers<Response>();
	const requests: object[] = [];
	const allowed = { ...safety, muted: [] };
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input === '/oauth/players') return Response.json([]);
		requests.push(JSON.parse(String(init.body)));

		if (requests.length === 1) return Response.json(allowed);

		if (requests.length === 3)
			return Response.json({ ...allowed, revision: 'second', blocked: [subject] });

		return requests.length === 2 ? pageCheck.promise : stale.promise;
	});
	const reader = await render(MemberSceneThread, thread);
	await expect.element(reader.getByText('First passage')).toBeVisible();
	await reader.rerender({ scene: privatePage('Later passage', 1), laterPage: true });
	await expect.element(reader.getByText('Checking safety settings…')).toBeVisible();
	expect(document.body.textContent).not.toContain('Later passage');
	window.dispatchEvent(new Event('motet:safety-changed'));
	const hidden = reader.getByText('Hidden by safety settings');
	await expect.element(hidden).toBeVisible();
	pageCheck.resolve(Response.json(allowed));
	await reader.getByRole('button', { name: 'In character' }).click();
	await expect.element(hidden).toBeVisible();
	window.dispatchEvent(new Event('motet:safety-changed'));
	await expect.poll(() => requests.length).toBe(4);
	window.dispatchEvent(new Event('motet:stale-account'));
	stale.resolve(Response.json(allowed));
	await expect.element(reader.getByRole('alert')).toHaveTextContent('Reload');
	await expect.element(reader.getByRole('article')).not.toBeInTheDocument();
	expect(requests).toEqual(Array(4).fill({ actor, action: 'get' }));
});

// A reviewer may inspect a public version, not a substitute edit or the report after account change.
it('requires an explicit read and confirmation, and clears the reporter on lost access', async () => {
	await page.viewport(390, 844);
	const actions: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('getRecordVersion'))
			return Response.json({
				...post,
				cid: 'different',
				value: { $type: 'at.motet.pilot.post', body: 'Wrong version' }
			});
		const { action } = JSON.parse(String(init.body));
		actions.push(action);

		if (action === 'get') return Response.json(safety);

		if (action === 'history')
			return Response.json({ moderator: true, available: true, reports: [] });

		if (action === 'list') return Response.json({ moderator: true, reports: [report] });

		if (action === 'read')
			return Response.json({
				moderator: true,
				reports: [{ ...report, reporter, note: 'Private evidence' }]
			});

		return Response.json({ error: 'Forbidden' }, { status: 403 });
	});
	const screen = await render(Moderation, { actor });
	await screen.getByRole('button', { name: 'Open review queue' }).click();
	const row = screen.getByRole('button', { name: /rules/ });
	await expect.element(row).toBeVisible();
	expect(actions).not.toContain('read');
	await row.click();
	await expect.element(screen.getByText('Private evidence')).toBeVisible();
	await screen.getByRole('button', { name: 'Read reported version' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText('Wrong version')).not.toBeInTheDocument();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	vi.stubGlobal('confirm', () => false);
	const dismiss = screen.getByRole('button', { name: 'Dismiss', exact: true });
	await dismiss.click();
	expect(actions).not.toContain('dismiss');
	vi.stubGlobal('confirm', () => true);
	await dismiss.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/confirm/);
	await expect.element(screen.getByText(reporter)).not.toBeInTheDocument();
	await expect.element(screen.getByText('Private evidence')).not.toBeInTheDocument();
});

// Pagination is private: a switched account or stale cursor must not repopulate another player’s history.
it('drops an older reports page delivered after leaving the account', async () => {
	const pending = Promise.withResolvers<Response>();
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		requests.push(String(init.body));

		return requests.length === 1
			? Response.json({ reports: [report], cursor: report.id })
			: pending.promise;
	});
	const screen = await render(Reports, { actor });
	await screen.getByRole('button', { name: 'Older reports' }).click();
	window.dispatchEvent(new Event('motet:leaving-account'));
	pending.resolve(Response.json({ reports: [{ ...report, subject: reporter }] }));
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText(reporter)).not.toBeInTheDocument();
	expect(requests.map((body) => JSON.parse(body))).toEqual([
		{ actor, action: 'history' },
		{ actor, action: 'history', cursor: report.id }
	]);
});

// A permissive content setting must not override spoilers, blocks, or mixed self-labels.
it('applies the strongest restriction and still folds normalised muted words', () => {
	const item = { author: subject, text: 'The shipwreck', content: true };
	expect(visibility(safety, { ...item, spoiler: true })).toBe('hidden');
	expect(visibility({ ...safety, blocked: [subject] }, item)).toBe('hidden');
	expect(
		visibility(null, {
			...item,
			record: { labels: { values: [{ val: 'spoiler' }, { val: '!hide' }] } }
		})
	).toBe('hidden');
	expect(
		visibility(safety, {
			...item,
			record: { labels: { $type: 'mismatch', values: [{ val: 'bot' }] } }
		})
	).toBe('hidden');
	expect(visibility({ ...safety, words: ['café'] }, { text: 'At the CAFE\u0301.' })).toBe(
		'Muted word'
	);
});
