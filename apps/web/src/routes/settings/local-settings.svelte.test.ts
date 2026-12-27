import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { nextTid } from '#lib/tid.js';
import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
import MemberSceneThread from '#lib/member-play/MemberSceneThread.svelte';
import { readRecentWorlds, recordRecentWorld } from '#lib/motet/recent-worlds.js';
import PublicComposer from '../w/[world]/play/[scene]/PublicComposer.svelte';
import { changeDraft, draftKey, readDraft } from '../w/[world]/play/[scene]/public-draft.js';
import { setPlace, readPlaces } from '../w/[world]/play/reading.js';
import LanguageTime from './LanguageTime.svelte';
import Privacy from './Privacy.svelte';
import Writing from './Writing.svelte';
import YourData from './YourData.svelte';
import { exportRecords, localRecords } from './local-records.js';

const author = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:public';
const first = { author, world, scene: 'day' };
const second = { author: `${author}2`, world, scene: 'night' };
const draft = { body: 'At dawn.', register: 'in-character', op: nextTid() };
const signal = new AbortController().signal;

afterEach(() => {
	vi.unstubAllGlobals();
	localStorage.clear();
});

// Hiding Home alone would let visits made during a pause reappear later.
it('pauses public visits without deleting previous history or explicit saved places', async () => {
	setPlace(author, world, first.scene, { epoch: 0, seq: 5 });
	recordRecentWorld({ did: world });
	const screen = await render(Privacy);
	const history = screen.getByRole('switch', { name: 'Remember public Worlds' });
	await history.click();
	recordRecentWorld({ did: 'did:plc:paused' });
	expect(readRecentWorlds()).toHaveLength(0);
	await history.click();
	expect(readRecentWorlds().map(({ actor }) => actor)).toEqual([world]);
	vi.stubGlobal('confirm', () => true);
	await screen.getByRole('button', { name: 'Clear recent Worlds' }).click();
	expect(readRecentWorlds()).toHaveLength(0);
	expect(readPlaces(author)[0]?.seq).toBe(5);
});

// A shared editor must not let browser spelling services see private drafts.
it('applies writing preferences on reopening both editors without saving private prose', async () => {
	const controls = await render(Writing);
	await controls.getByRole('combobox', { name: 'Writing language' }).selectOptions('pl');
	await controls.getByRole('switch', { name: 'Show word count' }).click();
	await controls.getByRole('switch', { name: 'Allow saving public drafts' }).click();
	await controls.unmount();

	const editor = await render(PublicComposer, {
		...first,
		blocked: false,
		closed: false,
		onpost: vi.fn()
	});

	const input = editor.getByRole('textbox', { name: 'Write a post' });
	await expect.element(input).toHaveAttribute('lang', 'pl');
	await expect.element(input).toHaveAttribute('spellcheck', 'true');
	await input.fill('Dzień dobry!');
	await expect.element(editor.getByText('2 words')).toBeVisible();
	expect(editor.getByRole('button', { name: 'Save draft' }).elements()).toHaveLength(0);
	await editor.unmount();

	const privateEditor = await render(MemberPostControls, {
		actor: author,
		selection: crypto.randomUUID()
	});

	const privateInput = privateEditor.getByRole('textbox', { name: 'Write a post' });
	await expect.element(privateInput).toHaveAttribute('spellcheck', 'false');
	await privateInput.fill('Secret from everyone.');
	await expect.element(privateEditor.getByText('3 words')).toBeVisible();
	expect(JSON.stringify([localStorage, sessionStorage])).not.toContain('Secret');
});

// Formatting the date separately in UTC would report the wrong day after midnight.
it('applies the selected time zone to both the day and the clock on a post', async () => {
	const settings = await render(LanguageTime);
	await settings.getByRole('combobox', { name: 'Time zone' }).selectOptions('Europe/Warsaw');
	await settings.getByRole('radio', { name: '2026-03-31' }).click();
	await settings.getByRole('radio', { name: '24-hour' }).click();
	await settings.unmount();
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(
			url === '/oauth/players'
				? []
				: { revision: '1', content: 'show', spoilers: 'warn', words: [], muted: [], blocked: [] }
		)
	);

	const screen = await render(MemberSceneThread, {
		actor: author,
		laterPage: false,
		busy: false,
		onback: vi.fn(),
		onpage: vi.fn(),
		scene: {
			title: 'Daybreak',
			places: [
				{
					kind: 'post',
					author,
					register: 'in-character',
					place: { epoch: 0, seq: 1 },
					body: 'Now',
					createdAt: '2026-06-30T22:17:00Z'
				}
			]
		}
	});

	await expect.element(screen.getByRole('article')).toHaveTextContent('2026-07-01 · 00:17');
});

// A prefix match or spreading the raw value could include another player's data or browser secrets.
it('exports the account’s drafts, pinned replies and places without extra fields or retry IDs', async () => {
	const reply = { uri: `at://${second.author}/at.motet.pilot.post/abc`, cid: 'original' };
	await changeDraft(second, null, { ...draft, body: 'Other player' }, signal);
	setPlace(second.author, world, second.scene, { epoch: 0, seq: 7 });
	setPlace(author, world, first.scene, { epoch: 0, seq: 2 });
	localStorage.setItem(
		draftKey(first),
		JSON.stringify({ ...first, ...draft, reply, session: 'Secret', extra: 'Unexpected' })
	);
	localStorage.setItem(
		draftKey({ ...first, scene: 'stolen' }),
		JSON.stringify({ ...second, ...draft, body: 'Injection' })
	);
	const malformed = { ...first, scene: 'malformed' };
	localStorage.setItem(
		draftKey(malformed),
		JSON.stringify({ ...malformed, ...draft, reply: { ...reply, session: 'Secret' } })
	);
	const result = exportRecords(localRecords(author));
	expect(JSON.parse(result)).toEqual({
		author,
		drafts: [{ world, scene: first.scene, body: draft.body, register: draft.register, reply }],
		places: [{ world, scene: first.scene, epoch: 0, seq: 2 }]
	});
	expect(result).not.toContain(draft.op);
	expect(result).not.toMatch(/night|Other player|Unexpected|Injection|Secret/);
});

// A newer mark in another tab must survive clearing an outdated list.
it('clears only reviewed places without changing another account’s place or a newer mark', async () => {
	setPlace(author, world, first.scene, { epoch: 0, seq: 5 });
	setPlace(second.author, world, first.scene, { epoch: 0, seq: 9 });
	vi.stubGlobal('fetch', async () => Response.json({ accounts: [{ did: author }] }));
	vi.stubGlobal('confirm', () => true);
	const screen = await render(YourData, { did: author });
	await screen.getByRole('button', { name: 'View records' }).click();
	const place = screen.getByRole('link', { name: /day/ });
	await expect.element(place).toHaveAttribute('href', '/w/did%3Aplc%3Apublic/play/day?from=0:5');
	setPlace(author, world, first.scene, { epoch: 0, seq: 8 });
	const clear = screen.getByRole('button', { name: 'Clear saved places' });
	await clear.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('saved places changed');
	expect(readPlaces(author)[0]?.seq).toBe(8);
	await clear.click();
	await expect.element(place).not.toBeInTheDocument();
	expect(readPlaces(author)).toHaveLength(0);
	expect(readPlaces(second.author)[0]?.seq).toBe(9);
});

// Confirmation belongs to the reviewed revision, and not to a later save or a different active player.
it('rechecks the active account and refuses stale deletions, then removes only a reviewed copy', async () => {
	const saved = await changeDraft(first, null, draft, signal);
	await changeDraft(second, null, draft, signal);
	let active = author;
	vi.stubGlobal('fetch', async () => Response.json({ accounts: [{ did: active }] }));
	vi.stubGlobal('confirm', () => true);
	const screen = await render(YourData, { did: author });
	const view = screen.getByRole('button', { name: 'View records' });
	const discard = screen.getByRole('button', { name: 'Delete saved draft' });
	await view.click();
	await expect.element(discard).toBeVisible();
	active = second.author;
	await discard.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('account changed');
	expect(readDraft(first)).toEqual(saved);
	active = author;
	await view.click();
	await expect.element(discard).toBeVisible();
	const later = await changeDraft(first, saved, { ...draft, body: 'A newer copy' }, signal);
	await discard.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('saved copy changed');
	expect(readDraft(first)).toEqual(later);
	await view.click();
	await discard.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Saved draft deleted');
	expect(readDraft(first)).toBeNull();
	expect(readDraft(second)?.draft.body).toBe(draft.body);
});
