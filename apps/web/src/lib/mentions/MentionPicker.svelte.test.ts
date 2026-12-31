import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import '../../app.css';
import MentionPicker from './MentionPicker.svelte';

const author = 'did:plc:writer';
const players = Array.from({ length: 9 }, (_, i) => `did:plc:player${i}`);
const cast = [author, ...players, players[0]];

const filters = {
	revision: '1',
	words: [],
	muted: [],
	blocked: [],
	content: 'warn',
	spoilers: 'warn'
};

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A duplicate cast entry or identical display names must not notify a second
// player or consume a second slot. At the limit writers can still change their mind.
it('chooses by player rather than label and never looks up the cast', async () => {
	await page.viewport(390, 844);
	const requests: string[] = [];

	vi.stubGlobal('fetch', async (url: string) => {
		requests.push(url);

		return Response.error();
	});

	const screen = await render(MentionPicker, { author, cast, filters, name: () => 'River' });
	await screen.getByText('Mention players').click();

	const player = (index: number) =>
		screen.getByRole('checkbox', { name: new RegExp(players[index]) });

	await expect.element(screen.getByText(author)).not.toBeInTheDocument();

	for (let index = 0; index < 8; index++) await player(index).click();
	await expect.element(player(8)).toBeDisabled();
	await player(0).click();
	await player(8).click();
	await expect.element(player(0)).not.toBeChecked();
	await expect.element(player(0)).toBeDisabled();
	await expect.element(player(8)).toBeChecked();
	expect(requests).toEqual([]);
});

// Hidden checkboxes must not keep an invisible recipient in the pending post.
it('drops removed or muted players without restoring a selection on return', async () => {
	const screen = await render(MentionPicker, { author, cast, filters });
	await screen.getByText('Mention players').click();
	const removed = screen.getByRole('checkbox', { name: players[0] });
	const muted = screen.getByRole('checkbox', { name: players[1] });
	await removed.click();
	await muted.click();
	await screen.rerender({
		cast: [author, ...players.slice(1)],
		filters: { ...filters, muted: [players[1]] }
	});
	await expect.element(removed).not.toBeInTheDocument();
	await expect.element(muted).not.toBeInTheDocument();
	await screen.rerender({ cast, filters });
	await expect.element(removed).not.toBeChecked();
	await expect.element(muted).not.toBeChecked();
	await muted.click();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(document.body.textContent).not.toContain(players[1]);
	hidden.mockReturnValue(false);
	notifyAccounts([{ did: author, handle: 'writer.test' }]);
	await screen.getByText('Mention players').click();
	await expect.element(muted).not.toBeChecked();
});
