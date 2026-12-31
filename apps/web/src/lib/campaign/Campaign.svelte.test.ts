import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import LanguageTime from '../../routes/settings/LanguageTime.svelte';
import type { Book, Entry } from './api.js';
import Campaign from './Campaign.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const other = 'did:plc:cccccccccccccccccccccccc';
const props = { actor, world, membersOnly: false };
const member = { ...props, membersOnly: true };

const book: Book = {
	...props,
	audience: 'members',
	archived: false,
	lore: true,
	scenes: true,
	entries: []
};

const places: Entry[] = Array.from('234567abcde', (suffix, index) => ({
	id: `3mbw7n5hz222${suffix}`,
	revision: `3mbw7n5hz222${suffix}`,
	author: other,
	attendance: [],
	content: { kind: 'location', title: `Station ${index + 1}`, body: '', links: [] }
}));

const chapter: Entry = {
	id: '3mbw7n5hz222f',
	revision: '3mbw7n5hz222f',
	author: other,
	attendance: [],
	content: {
		kind: 'chapter',
		title: 'Arrival in the marsh',
		date: '2040-04-04',
		body: 'A *cold* morning.',
		links: []
	}
};

const event = {
	...chapter,
	id: '3mbw7n5hz222g',
	revision: '3mbw7n5hz222g',
	content: {
		kind: 'event',
		title: 'A new crossing',
		date: '2040-04-02',
		body: '[Read outside](/w/hidden)',
		links: [chapter.id]
	}
};

const meeting = {
	...chapter,
	content: {
		kind: 'session',
		title: 'Crossing the bridge',
		startsAt: '2040-04-02T22:15:00-03:30',
		body: 'Bring a map.',
		links: []
	}
};

function button(name: string | RegExp) {
	return page.getByRole('button', { name });
}

function tabSwitch() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));

	return () => {
		hidden.mockReturnValue(false);
		document.dispatchEvent(new Event('visibilitychange'));
	};
}

afterEach(() => {
	vi.useRealTimers();
	vi.restoreAllMocks();
	localStorage.clear();
	vi.unstubAllGlobals();
});

// Creation order is not story order. A public reader or form would also
// send a member's search, linked title or entry ID outside this campaign.
it('orders the whole timeline by calendar date and follows links without public navigation', async () => {
	await page.viewport(1120, 780);

	const answers = [
		{ ...book, entries: [...places, chapter], cursor: chapter.id },
		{ ...book, entries: [event] }
	];

	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push({
			target: input,
			method: request.method,
			actor: request.headers.get('X-Motet-Account'),
			body: await request.json()
		});

		return Response.json(answers.shift());
	});
	const screen = await render(Campaign, props);
	await expect.element(button(chapter.content.title)).toBeVisible();
	const rows = screen.getByRole('listitem').elements();
	expect(rows[0].textContent).toContain(event.content.title);
	expect(rows[1].textContent).toContain(chapter.content.title);
	await screen.getByRole('searchbox').fill('crossing');
	await expect.element(button(chapter.content.title)).not.toBeInTheDocument();
	await button(event.content.title).click();
	await expect.element(screen.getByRole('link')).not.toBeInTheDocument();
	await button(chapter.content.title).click();
	await expect.element(screen.getByText('cold')).toBeVisible();
	await expect.element(button('Delete chapter')).toBeDisabled();
	await button('Back').click();
	await expect.element(screen.getByRole('heading', { name: event.content.title })).toBeVisible();
	const route = { target: '/xrpc/at.motet.pilot.campaign', method: 'POST', actor };
	const body = { ...props, audience: 'members', action: 'list' };
	expect(requests).toEqual([
		{ ...route, body },
		{ ...route, body: { ...body, cursor: chapter.id } }
	]);
	const stored = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const value of ['crossing', chapter.id, chapter.content.title])
		expect(stored).not.toContain(value);
});

// Publishing the first page before checking the continuation could reveal stale private entries.
it.each([
	{ actor: other },
	{ world: other },
	{ membersOnly: true },
	{ audience: 'gm' },
	{ archived: true },
	{ lore: false }
])(
	'conceals the entire collection when a subsequent response changes scope: %o',
	async (change) => {
		replies(
			Response.json({ ...book, entries: [...places, chapter], cursor: chapter.id }),
			Response.json({ ...book, entries: [event], ...change })
		);
		const screen = await render(Campaign, props);
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(screen.getByRole('listitem')).not.toBeInTheDocument();
	}
);

// A chain of journal links cannot be broken by the owner after an author leaves.
// A chapter linking back is different: its editor can still remove the link.
it('offers related entries without closing a loop through other journals', async () => {
	const first = {
		...chapter,
		author: actor,
		content: { kind: 'journal', title: 'The ford', body: '', links: [] }
	};

	const second = { ...event, content: { ...event.content, kind: 'journal' } };

	const third = {
		...second,
		id: '3mbw7n5hz222h',
		revision: '3mbw7n5hz222h',
		content: { ...second.content, title: 'Downstream', links: [second.id] }
	};

	const crossing = {
		...chapter,
		id: '3mbw7n5hz222i',
		revision: '3mbw7n5hz222i',
		content: { ...chapter.content, links: [first.id] }
	};

	replies(Response.json({ ...book, entries: [first, second, third, crossing] }));
	const screen = await render(Campaign, props);
	await button('Journals').click();
	await button(first.content.title).click();
	await button('Edit journal').click();

	for (const entry of [second, third])
		await expect
			.element(screen.getByRole('option', { name: entry.content.title }))
			.not.toBeInTheDocument();
	await screen.getByRole('combobox').selectOptions(crossing.id);
	await expect.element(button(/Remove link to Arrival in the marsh/)).toBeVisible();
});

// A fresh create would duplicate the journal. A refused retry must not unlock an edited resend.
it('preserves one exact member journal operation across lost replies, tab switches and a later conflict', async () => {
	await page.viewport(360, 780);

	const journal = {
		...chapter,
		author: actor,
		content: { kind: 'journal', title: 'Wet boots', body: 'A little further.', links: [chapter.id] }
	};

	const before = { ...book, ...member, lore: false, scenes: false, entries: [chapter] };

	const after = {
		...before,
		entries: [{ ...journal, id: '3mbw7n5hz222h', revision: '3mbw7n5hz222h' }]
	};

	const requests = replies(
		Response.json(before),
		Response.error(),
		Response.json(after),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(after),
		Response.json(after)
	);

	const screen = await render(Campaign, member);
	await button('Journals').click();
	await button('New journal').click();
	await screen.getByLabelText('Title').fill(journal.content.title);
	await screen.getByLabelText('Text', { exact: true }).fill(journal.content.body);
	await screen.getByRole('combobox').selectOptions(chapter.id);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await button('Save journal').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	const show = tabSwitch();
	expect(document.body.textContent).not.toContain(journal.content.body);
	show();
	await button('Retry same change').click();
	await button('Check campaign access').click();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await button('Retry same change').click();
	await expect.element(button(journal.content.title)).toBeVisible();
	expect(requests[1]).toEqual({
		...member,
		audience: 'members',
		action: 'create',
		content: journal.content,
		op: expect.any(String)
	});
	expect(requests[3]).toEqual(requests[1]);
	expect(requests[5]).toEqual(requests[1]);
});

// Revoking a grant while the player is away must not restore GM text on tab return.
it('opens GM notes only on request, and never shows the draft after loss of access', async () => {
	const note = {
		...chapter,
		content: { kind: 'note', title: 'The decoy', body: 'Hidden in the mill.', links: [] }
	};

	const requests = replies(
		Response.json({ ...book, ...member }),
		Response.json({ ...book, ...member, audience: 'gm', entries: [note] }),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ ...book, ...member, lore: false })
	);

	const screen = await render(Campaign, member);
	await expect.element(button('GM notes')).toBeVisible();
	expect(requests).toHaveLength(1);
	await button('GM notes').click();
	await button(note.content.title).click();
	await button('Edit note').click();
	await screen.getByLabelText('Text', { exact: true }).fill('Still hidden');
	const show = tabSwitch();
	expect(document.body.textContent).not.toContain(note.content.title);
	expect(document.querySelector('textarea')).toBeNull();
	show();
	await expect.element(button('Open GM notes')).toBeVisible();
	expect(requests).toHaveLength(2);
	await button('Open GM notes').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await button('Member entries').click();
	await expect.element(button('Journals')).toBeVisible();
	await expect.element(button('GM notes')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	expect(requests.slice(1, 3)).toEqual(
		Array(2).fill({ ...member, action: 'list', audience: 'gm' })
	);
});

// The early and late shifts have different written dates. In Warsaw both fall
// on leap day, across two pages, while the written leap date belongs to March.
it('groups the full calendar by the reader’s time zone and conceals dates on lost access', async () => {
	await page.viewport(360, 780);
	const settings = await render(LanguageTime);
	await settings.getByRole('combobox', { name: 'Time zone' }).selectOptions('Europe/Warsaw');
	await settings.unmount();
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(new Date('2028-02-28T22:00:00Z'));

	const session = (base: Entry, title: string, startsAt: string) => ({
		...base,
		content: { ...meeting.content, title, startsAt }
	});

	const march = session(places[0], 'First thaw', '2028-02-29T23:30:00Z');
	const evening = session(places[1], 'Night market', '2028-03-01T04:30:00+07:00');
	const past = session(places[2], 'Old market', '2028-02-28T20:00:00Z');
	const morning = session(event, 'Morning market', '2028-02-28T15:20:00-08:00');
	const player = { ...book, ...member, lore: false, scenes: false };
	const entries = [march, evening, past, ...places.slice(3), chapter];

	const requests = replies(
		Response.json({ ...player, entries, cursor: chapter.id }),
		Response.json({ ...player, entries: [morning] }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(Campaign, member);
	await button('Sessions').click();
	await expect.element(screen.getByText('Times in Europe/Warsaw')).toBeVisible();
	await expect.element(button('New session')).not.toBeInTheDocument();
	const rows = screen.getByRole('listitem');
	expect(rows.elements()[0].textContent).toContain(morning.content.title);
	await button('Calendar').click();
	await expect.element(screen.getByRole('table', { name: 'February 2028' })).toBeVisible();
	await expect.element(button(march.content.title)).not.toBeInTheDocument();
	await button('Next month').click();
	await expect.element(button(march.content.title)).toBeVisible();
	await expect.element(button(evening.content.title)).not.toBeInTheDocument();
	await button('Previous month').click();
	const leapDay = button(/February 29, 2028 · 2 sessions/);
	await leapDay.click();
	await expect.element(button(past.content.title)).not.toBeInTheDocument();
	expect(rows.elements()).toHaveLength(2);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await screen.getByRole('searchbox').fill('thaw');
	await expect.element(button(march.content.title)).toBeVisible();
	await expect.element(leapDay).not.toBeInTheDocument();
	await screen.getByRole('searchbox').fill('');
	await expect.element(leapDay).toHaveAttribute('aria-pressed', 'true');
	await leapDay.click();
	await expect.element(button(past.content.title)).toBeVisible();
	await expect.element(leapDay).toHaveFocus();
	await userEvent.keyboard('{Enter}');
	await expect.element(button(past.content.title)).not.toBeInTheDocument();
	const show = tabSwitch();
	expect(document.body.textContent).not.toContain(morning.content.title);
	expect(screen.getByRole('table').elements()).toHaveLength(0);
	show();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(button('Calendar')).not.toBeInTheDocument();
	expect(requests).toHaveLength(3);
	const stored = JSON.stringify([location.href, history.state, localStorage, sessionStorage]);

	for (const secret of [morning.id, morning.content.title, '2028-02', 'thaw'])
		expect(stored).not.toContain(secret);
});

// A save refreshes the campaign. Do not lose the player’s filter, show
// another attendee's answer or reply to a different session on the same day.
it('returns to the selected date and shows my confirmed answer on the correct session', async () => {
	await page.viewport(1120, 780);
	const otherMeeting = { ...event, content: { ...meeting.content, title: 'Return to town' } };
	const player = { ...book, ...member, lore: false, scenes: false };

	const attendance = [
		{ member: 'did:plc:222222222222222222222222', answer: 'yes' },
		{ member: actor, answer: 'maybe' }
	];

	const changed = { ...meeting, revision: '3mbw7n5hz222j', attendance };

	const requests = replies(
		Response.json({ ...player, entries: [meeting, otherMeeting] }),
		Response.json({ ...player, entries: [changed, otherMeeting] })
	);

	const screen = await render(Campaign, member);
	await button('Sessions').click();
	const search = screen.getByRole('searchbox');
	await search.fill('bridge');
	await button('Calendar').click();
	const day = button(/ · 1 session$/);
	await day.click();
	const row = button(meeting.content.title);
	await row.click();
	await button('Maybe').click();
	await expect.element(button('Clear RSVP')).toBeVisible();
	await button('Back').click();
	await expect.element(day).toHaveAttribute('aria-pressed', 'true');
	await expect.element(search).toHaveValue('bridge');
	await expect.element(row).toHaveTextContent('Your RSVP: Maybe');
	await expect.element(row).toHaveTextContent('1 going');
	await button('All dates').click();
	await search.fill('');
	await expect.element(button(otherMeeting.content.title)).toHaveTextContent('Your RSVP: No reply');
	expect(requests[1]).toMatchObject({
		...member,
		action: 'rsvp',
		id: meeting.id,
		revision: meeting.revision,
		answer: 'maybe'
	});
});

// A frozen mount time would advertise a past start until a player reopened
// the campaign. Moving the boundary must not make another private request.
it('moves a session out of Upcoming at its start while the list stays open', async () => {
	vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] });
	const start = Date.now() + 90_000;
	const content = { ...meeting.content, startsAt: new Date(start).toISOString() };
	const requests = replies(Response.json({ ...book, entries: [{ ...meeting, content }] }));
	const screen = await render(Campaign, props);
	await button('Sessions').click();
	const upcoming = screen.getByRole('heading', { name: 'Upcoming' });
	await expect.element(upcoming).toBeVisible();
	await vi.advanceTimersByTimeAsync(start - Date.now() - 1);
	expect(upcoming.element()).toBeVisible();
	await vi.advanceTimersByTimeAsync(1);
	expect(upcoming.elements()).toHaveLength(0);
	expect(screen.getByRole('heading', { name: 'Past sessions' }).element()).toBeVisible();
	expect(button(content.title).element()).toBeVisible();
	expect(requests).toHaveLength(1);
});

// Converting the organizer's original offset to this browser's zone on a
// prose-only edit could wipe attendance. RSVP must use the new revision.
it('keeps the original start when editing details and closes RSVP on archive', async () => {
	await page.viewport(375, 780);

	const saved = {
		...meeting,
		revision: '3mbw7n5hz222j',
		content: { ...meeting.content, body: 'Bring two maps.' }
	};

	const last = {
		...saved,
		revision: '3mbw7n5hz222k',
		attendance: [{ member: actor, answer: 'yes' }]
	};

	const requests = replies(
		Response.json({ ...book, entries: [meeting] }),
		Response.json({ ...book, entries: [saved] }),
		Response.json({ ...book, entries: [last] }),
		Response.json({ ...book, entries: [last], archived: true })
	);

	const screen = await render(Campaign, props);
	await button('Sessions').click();
	await button(meeting.content.title).click();
	await button('Edit session').click();
	await screen.getByLabelText('Text', { exact: true }).fill(saved.content.body);
	await button('Save session').click();
	await expect.element(screen.getByText(saved.content.body)).toBeVisible();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await screen.getByRole('button', { name: 'Going', exact: true }).click();
	await expect.element(button('Clear RSVP')).toBeVisible();
	await button('Refresh').click();
	await button(meeting.content.title).click();
	await expect.element(screen.getByText('Archived', { exact: false })).toBeVisible();
	await expect.element(button('Edit session')).not.toBeInTheDocument();
	await expect.element(button('Going')).not.toBeInTheDocument();
	const common = { ...props, id: meeting.id, audience: 'members', op: expect.any(String) };
	expect(requests[1]).toEqual({
		...common,
		action: 'save',
		revision: meeting.revision,
		content: saved.content
	});
	expect(requests[2]).toEqual({
		...common,
		action: 'rsvp',
		revision: saved.revision,
		answer: 'yes'
	});
});

// A late continuation after a switch must neither restore protected text nor
// ask the new browser account for any further pages.
it('stops pagination when the active account changes during a read', async () => {
	const pending = Promise.withResolvers<Response>();
	const fetcher = vi.fn(() => pending.promise);
	vi.stubGlobal('fetch', fetcher);
	const screen = await render(Campaign, member);
	await expect.element(screen.getByText('Loading campaign…')).toBeVisible();
	window.dispatchEvent(new Event('motet:leaving-account'));
	pending.resolve(
		Response.json({ ...book, ...member, entries: [...places, chapter], cursor: chapter.id })
	);
	await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
	expect(fetcher).toHaveBeenCalledTimes(1);
	await expect.element(button(chapter.content.title)).not.toBeInTheDocument();
});

// A GM can moderate someone else's journal but cannot rewrite their byline.
it('offers removal without editing when reading a different player’s journal', async () => {
	const journal = { ...chapter, content: { ...chapter.content, kind: 'journal' } };
	replies(Response.json({ ...book, entries: [journal] }));
	const screen = await render(Campaign, props);
	await button('Journals').click();
	await button(journal.content.title).click();
	await expect.element(button('Delete journal')).toBeVisible();
	await expect.element(button('Edit journal')).not.toBeInTheDocument();
	await expect.element(screen.getByText(other, { exact: false })).toBeVisible();
});

// A fresh list may have a later revision. It must not turn a paused draft
// into an unreviewed overwrite of a different GM's work.
it('keeps unsaved text selectable but read-only after an intervening edit', async () => {
	const revised = { ...chapter, revision: '3mbw7n5hz222m' };

	const requests = replies(
		Response.json({ ...book, entries: [chapter] }),
		Response.json({ ...book, entries: [revised] })
	);

	const screen = await render(Campaign, props);
	await button(chapter.content.title).click();
	await button('Edit chapter').click();
	const text = screen.getByLabelText('Text', { exact: true });
	await text.fill('Unfinished ending');
	const show = tabSwitch();
	expect(document.querySelector('textarea')).toBeNull();
	show();
	await expect.element(text).toHaveValue('Unfinished ending');
	await expect.element(text).toHaveAttribute('readonly');
	await expect.element(button('Save chapter')).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
});

// A fourth pin displaces, but must not remove, the oldest. Pin order follows
// edits, not creation. A dropped unpin response must not start another edit.
it('lets Scenes editors manage pins by revision without granting access to Lore editors', async () => {
	const announcements = places.slice(0, 4).map(({ id, author, attendance }, i) => ({
		id,
		author,
		attendance,
		revision: `3mbw7n5hz222${'kihj'[i]}`,
		content: {
			kind: 'announcement',
			title: `Dock ${i}`,
			body: '![Key](/key)',
			links: [],
			pinned: true
		}
	}));

	const pin = announcements[0];

	const unpinned = {
		...pin,
		revision: '3mbw7n5hz222m',
		content: { ...pin.content, pinned: false }
	};

	const before = { ...book, lore: false, entries: announcements };
	const after = { ...before, entries: [unpinned, ...announcements.slice(1)] };

	const requests = replies(
		Response.json(before),
		Response.error(),
		Response.json(after),
		Response.json(after),
		Response.json({ ...after, lore: true, scenes: false })
	);

	const screen = await render(Campaign, props);
	const pins = screen.getByRole('region', { name: 'Pinned announcements' });
	await expect.element(pins).toBeVisible();
	const rows = pins.getByRole('listitem').elements();
	expect(rows).toHaveLength(3);
	expect(rows[0].textContent).toContain('Dock 0');
	expect(rows[1].textContent).toContain('Dock 3');
	expect(rows[2].textContent).toContain('Dock 1');
	await button(pin.content.title).click();
	await expect.element(screen.getByText(pin.content.body)).toBeVisible();
	await button('Edit announcement').click();
	await expect.element(screen.getByRole('combobox')).not.toBeInTheDocument();
	await screen.getByRole('checkbox', { name: /Pin announcement/ }).click();
	await button('Save announcement').click();
	await button('Check campaign access').click();
	await button('Retry same change').click();
	await expect.element(pins.getByText('Dock 2')).toBeVisible();
	await expect.element(pins.getByText('Dock 0')).not.toBeInTheDocument();
	expect(requests[1]).toEqual({
		...props,
		audience: 'members',
		action: 'save',
		id: pin.id,
		revision: pin.revision,
		content: unpinned.content,
		op: expect.any(String)
	});
	expect(requests[3]).toEqual(requests[1]);
	await button('Refresh').click();
	await button('Announcements').click();
	await expect.element(button('New announcement')).not.toBeInTheDocument();
	await button(pin.content.title).click();
	await expect.element(button('Edit announcement')).not.toBeInTheDocument();
	await expect.element(button('Delete announcement')).not.toBeInTheDocument();
});

// A dangling incoming link could prevent a GM from taking down a notice.
it('keeps announcements separate from story dates and related entries in both directions', async () => {
	const content = { kind: 'announcement', title: 'Market day', body: '', links: [], pinned: true };
	const before = { ...book, ...member, entries: [chapter] };

	const requests = replies(
		Response.json(before),
		Response.json({ ...before, entries: [chapter, { ...event, content }] })
	);

	const screen = await render(Campaign, member);
	await button('Announcements').click();
	await button('New announcement').click();
	await screen.getByLabelText('Title').fill(content.title);
	await screen.getByRole('checkbox', { name: /Pin announcement/ }).click();
	await expect.element(screen.getByRole('combobox')).not.toBeInTheDocument();
	await button('Save announcement').click();
	await button('Journals').click();
	await button('New journal').click();
	await expect.element(screen.getByRole('combobox')).toBeVisible();
	await expect.element(screen.getByRole('option', { name: /Market day/ })).not.toBeInTheDocument();
	expect(requests[1]).toEqual({
		...member,
		audience: 'members',
		action: 'create',
		content,
		op: expect.any(String)
	});
});
