import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import WorldListing from './WorldListing.svelte';

const actor = 'did:plc:owner';
const world = 'did:plc:harbour';
const author = 'did:plc:sailor';
const rkey = '3jzfcijpj2z2a';
const uri = `at://${author}/at.motet.pilot.character/${rkey}`;

const entry = {
	author,
	card: { name: 'Sailor', uri, rkey, cid: 'card', createdAt: '2026-01-03T08:00:00Z' },
	sceneCount: 0,
	posts: 0,
	listingCid: 'listing'
};

const archived = {
	world,
	public: true,
	membersOnly: false,
	revision: 'archived',
	details: { displayName: 'Harbour', joinPolicy: 'invite', config: { archived: true } }
};

function replies(...responses: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(new URL(input, location.origin), init));

		return responses.shift() ?? Response.error();
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// A lost grant on the next page must not leave the previous cards selectable.
// A refusal with the same HTTP status is not a request for consent.
it('drops stale choices and renews only the displayed player’s missing card grant on request', async () => {
	const requests = replies(
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ characters: [entry.card], cursor: 'older' }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		Response.error()
	);

	const screen = await render(WorldListing, { actor: author, world });
	const pick = screen.getByRole('button', { name: 'Add existing character' });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	const card = screen.getByRole('button', { name: 'Sailor' });
	await pick.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(renew).not.toBeInTheDocument();
	await pick.click();
	await expect.element(card).toBeVisible();
	await screen.getByRole('button', { name: 'Next characters' }).click();
	await expect.element(renew).toBeVisible();
	await expect.element(card).not.toBeInTheDocument();
	expect(requests).toHaveLength(3);

	await renew.click();
	expect(requests).toHaveLength(4);
	const request = requests[3];
	expect(request.url).toBe(`${location.origin}/oauth/sign-in`);
	expect(request.headers.get('X-Motet-Account')).toBe(author);
	expect(Object.fromEntries(await request.formData())).toEqual({
		identifier: author,
		renew: 'true',
		returnTo: location.pathname
	});
});

// A reader should not fetch the roster. A retry after archiving must still
// target the shown listing, not a later replacement or the player's card.
it('checks ownership only on demand and retries the same archived listing removal', async () => {
	const requests = replies(
		Response.json(archived),
		Response.error(),
		Response.json({ author, world, rkey })
	);

	const screen = await render(WorldListing, { actor, world, entry });
	const controls = screen.getByRole('button', { name: 'World owner controls' });
	await expect.element(controls).toBeVisible();
	expect(requests).toHaveLength(0);
	await controls.click();
	await screen.getByRole('button', { name: 'Remove listing' }).click();
	await expect.element(screen.getByText(entry.card.name, { exact: true })).toBeVisible();
	expect(requests).toHaveLength(1);
	expect(requests[0].url).toMatch(/\.manageWorld$/);
	expect(await requests[0].json()).toEqual({ actor, world, action: 'get' });
	const confirm = screen.getByRole('button', { name: 'Confirm removal' });
	await confirm.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await confirm.click();
	await expect.element(screen.getByRole('status')).toBeVisible();
	expect(requests).toHaveLength(3);

	for (const request of requests) expect(request.headers.get('X-Motet-Account')).toBe(actor);
	const first = await requests[1].json();
	expect(first).toEqual({
		actor,
		world,
		author,
		rkey,
		swapRecord: entry.listingCid,
		action: 'remove',
		op: expect.any(String)
	});
	expect(await requests[2].json()).toEqual(first);
});

// Leaving ends membership, not the right to withdraw one's own public listing.
it('lets an author withdraw without a membership or World owner check', async () => {
	const requests = replies(Response.json({ author, world, rkey }));
	const screen = await render(WorldListing, { actor: author, world, entry });
	await screen.getByRole('button', { name: 'Remove listing' }).click();
	await screen.getByRole('button', { name: 'Confirm removal' }).click();
	await expect.element(screen.getByRole('status')).toBeVisible();
	expect(requests).toHaveLength(1);
	expect(requests[0].url).toMatch(/\.manageCharacter$/);
	expect(await requests[0].json()).toMatchObject({
		actor: author,
		author,
		world,
		action: 'remove'
	});
});

// Only a missing grant warrants renewal. A late reply must not reopen
// controls for the next account.
it('renews only a missing grant and ignores ownership received after departure', async () => {
	const late = Promise.withResolvers<Response>();

	const requests = replies(
		Response.json({ error: 'Forbidden' }, { status: 403 }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		late.promise
	);

	const screen = await render(WorldListing, { actor, world, entry });
	const controls = screen.getByRole('button', { name: 'World owner controls' });
	const renew = screen.getByRole('button', { name: 'Update permissions' });
	await controls.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(renew).not.toBeInTheDocument();
	await controls.click();
	await expect.element(renew).toBeVisible();
	await controls.click();
	expect(requests).toHaveLength(3);
	window.dispatchEvent(new Event('motet:leaving-account'));
	late.resolve(Response.json(archived));
	await new Promise(requestAnimationFrame);
	expect(requests[2].signal.aborted).toBe(true);
	await expect.element(screen.getByRole('button')).not.toBeInTheDocument();
});
