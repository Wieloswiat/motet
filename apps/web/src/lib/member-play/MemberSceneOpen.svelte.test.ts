import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import { opening } from './attempt.js';
import MemberSceneOpen from './MemberSceneOpen.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const player = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const world = 'did:plc:wwwwwwwwwwwwwwwwwwwwwwww';
const props = { actor, world, onrecheck: async () => {} };
const title = 'The silver chime';
const label = 'Low tide';

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	opening.write(actor, null);
});

// Bytes alone allow 121 ASCII characters. UTF-16 length rejects valid joined emoji.
it('keeps overlong titles editable and stages the exact title at both limits', async () => {
	const requests = replies(Response.json({ attempt: crypto.randomUUID() }));
	const screen = await render(MemberSceneOpen, props);
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	const field = screen.getByRole('textbox', { name: 'Scene title' });
	const review = screen.getByRole('button', { name: 'Review scene' });
	const limit = '🐈‍⬛'.repeat(120);

	for (const invalid of ['a'.repeat(121), limit + '\u0301']) {
		await field.fill(invalid);
		await review.click();
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect.element(field).toHaveValue(invalid);
		expect(requests).toHaveLength(0);
	}

	await field.fill(` ${limit} `);
	await review.click();
	await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
	await expect.element(screen.getByText(limit, { exact: true })).toBeVisible();
	expect(requests).toEqual([{ action: 'stage', world, title: limit, cast: [] }]);
});

// Manually chosen cast members need the same protection as names from the directory.
it('keeps an unfinished scene and pending cast entry out of the DOM until owner access returns', async () => {
	const requests = replies(
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ actor, world, owner: true, entries: [] })
	);

	const screen = await render(MemberSceneOpen, props);
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	const field = screen.getByRole('textbox', { name: 'Scene title' });
	const directory = screen.getByRole('textbox', { name: 'Directory label (optional)' });
	const cast = screen.getByRole('combobox', { name: 'Cast members (optional)' });
	await field.fill(title);
	await directory.fill(label);
	await cast.fill(player);
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.querySelector('input')).toBeNull();
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	const check = screen.getByRole('button', { name: 'Check cast access' });
	await check.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(screen.container.querySelector('input')).toBeNull();
	await check.click();
	await expect.element(field).toHaveValue(title);
	await expect.element(directory).toHaveValue(label);
	await expect.element(cast).toHaveValue(player);
	const list = { action: 'list', actor, world };
	expect(requests).toEqual([list, list]);
});

// Losing the first response cannot authorize displaying the draft on a later refusal.
it('conceals the reviewed scene on denial but keeps only the exact opaque retry available', async () => {
	const attempt = crypto.randomUUID();

	const requests = replies(
		Response.json({ attempt }),
		Response.error(),
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.error(),
		Response.json({ actor, world, owner: true, entries: [] })
	);

	const screen = await render(MemberSceneOpen, props);
	await screen.getByRole('button', { name: 'Open a scene' }).click();
	await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);
	await screen.getByRole('textbox', { name: 'Directory label (optional)' }).fill(label);
	await screen.getByRole('combobox', { name: 'Cast members (optional)' }).fill(player);
	await screen.getByRole('button', { name: 'Review scene' }).click();
	await screen.getByRole('button', { name: 'Open scene', exact: true }).click();
	const retry = screen.getByRole('button', { name: 'Retry the same opening' });
	await expect.element(retry).toBeEnabled();
	await expect.element(screen.getByText(title)).toBeVisible();
	await retry.click();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();

	for (const value of [title, label, player]) {
		expect(screen.container.innerHTML).not.toContain(value);
		expect(
			JSON.stringify([localStorage, sessionStorage, history.state, location.href])
		).not.toContain(value);
	}

	await retry.click();
	await expect.element(retry).toBeEnabled();
	expect(screen.container.textContent).not.toContain(title);
	expect(opening.read(actor)).toBe(attempt);
	await screen.getByRole('button', { name: 'Check draft access' }).click();
	await expect.element(screen.getByText(title)).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Edit scene' })).not.toBeInTheDocument();
	expect(opening.read(actor)).toBe(attempt);
	expect(requests.slice(1)).toEqual([
		{ attempt },
		{ attempt },
		{ attempt },
		{ action: 'list', actor, world }
	]);
});
