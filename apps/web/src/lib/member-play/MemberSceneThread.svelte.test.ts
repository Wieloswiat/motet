import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberSceneThread from './MemberSceneThread.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const author = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const createdAt = '2026-12-24T11:23:00.123456Z';

const props = {
	actor,
	laterPage: false,
	busy: false,
	onback: vi.fn(),
	onpage: vi.fn(async () => {})
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A pressed chip alone would miss styles that force both lanes to remain visible.
it('shows only the chosen lane and restores both without another scene read', async () => {
	vi.stubGlobal('fetch', async () => Response.json([]));

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'Two voices',
			places: [
				{
					kind: 'post',
					author,
					register: 'in-character',
					body: 'In the forest',
					place: { epoch: 1, seq: 0 }
				},
				{
					kind: 'post',
					author,
					register: 'out-of-character',
					body: 'Before next week',
					place: { epoch: 1, seq: 1 }
				}
			]
		}
	});

	const story = screen.getByText('In the forest');
	const aside = screen.getByText('Before next week');
	await screen.getByRole('button', { name: 'In character' }).click();
	await expect.element(story).toBeVisible();
	await expect.element(aside).not.toBeVisible();
	await screen.getByRole('button', { name: 'Out of character' }).click();
	await expect.element(aside).toBeVisible();
	await expect.element(story).not.toBeVisible();
	await screen.getByRole('button', { name: 'All' }).click();
	await expect.element(story).toBeVisible();
	await expect.element(aside).toBeVisible();
	expect(props.onpage).not.toHaveBeenCalled();
});

// A reader must not send prose, the title or any scene IDs to a handle resolver.
// A handle is a hint, not a substitute for checking the author's exact identity.
it('labels only visible posts locally and keeps the pinned author inspectable', async () => {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push({
			input,
			actor: request.headers.get('X-Motet-Account'),
			body: await request.json()
		});

		return Response.json([{ did: author, handle: 'river.test' }]);
	});

	const screen = await render(MemberSceneThread, {
		...props,
		scene: {
			title: 'A private scene',
			places: [
				{
					kind: 'post',
					author,
					createdAt,
					register: 'in-character',
					body: 'A private passage',
					place: { epoch: 1, seq: 0 }
				},
				{ kind: 'withheld', place: { epoch: 1, seq: 1 } }
			]
		}
	});

	const byline = screen.getByText('@river.test');
	await expect.element(byline).toBeVisible();
	expect(requests).toEqual([
		{ input: '/oauth/players', actor, body: { action: 'labels', dids: [author] } }
	]);
	await byline.click();
	await expect.element(screen.getByText(author)).toBeVisible();
	const time = screen.getByRole('article').element().querySelector('time');
	expect(time?.dateTime).toBe(createdAt);
	await expect.element(screen.getByText('Post unavailable.')).toBeVisible();
});
