import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import '../../../../../../app.css';
import Sheet from './+page.svelte';

const session = { did: 'did:plc:alice', handle: 'alice.example.net' };
const world = { did: 'did:plc:harbour' };
const rkey = '3jzfcijpj2z2a';
const uri = `at://${session.did}/at.motet.pilot.character/${rkey}`;
const date = '2026-01-03T08:00:00Z';

const appearances = ['Pier', 'Harbour', 'Market', 'Crossing'].map((scene, seq) => ({
	scene,
	title: scene,
	place: { epoch: 2, seq },
	posts: 1,
	lastAt: date
}));

const data = {
	world,
	session,
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: false,
	entry: {
		author: session.did,
		card: { name: 'Sailor', uri, rkey, cid: 'card', createdAt: date },
		sceneCount: 4,
		posts: 4,
		firstAt: date,
		lastAt: date
	},
	scenes: appearances,
	paged: false,
	cursor: undefined,
	returnTo: '/'
};

function scene(title: string, state: string, cast: string[]) {
	return {
		uri: `at://${world.did}/at.motet.pilot.scene/${title}`,
		value: { $type: 'at.motet.pilot.scene', openedBy: cast[0], title, state, cast }
	};
}

const params = { world: world.did, author: session.did, rkey };

const scenes = [
	scene('Pier', 'open', [session.did]),
	scene('Harbour', 'closed', [session.did]),
	scene('Market', 'open', ['did:plc:bob'])
];

function replies(...statuses: (Response | Promise<Response>)[]) {
	const reads: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.includes('.listScenes?')) return Response.json({ scenes, cursor: 'next' });

		if (!url.endsWith('.membership')) return Response.error();
		reads.push(new Request(new URL(url, location.origin), init));

		return statuses.shift() ?? Response.error();
	});

	return reads;
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// Past appearances can outlive a cast removal, closure or archive. A partial scene
// listing cannot establish permission or erase a link to the admitted place.
it('offers a speaker only for an open scene with the author still in the public cast', async () => {
	await page.viewport(390, 844);

	const reads = replies(Response.json({ status: 'member', membersOnly: false }));
	const screen = await render(Sheet, { data, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await expect
		.element(write)
		.toHaveAttribute(
			'href',
			`/w/did%3Aplc%3Aharbour/play/Pier?character=${encodeURIComponent(uri)}#compose-heading`
		);
	expect(write.elements()).toHaveLength(1);
	expect(reads).toHaveLength(1);
	expect(reads[0].headers.get('X-Motet-Account')).toBe(session.did);
	expect(await reads[0].json()).toEqual({ actor: session.did, world: world.did, action: 'status' });
	await screen.rerender({ data: { ...data, world: { ...world, config: { archived: true } } } });
	await expect.element(write).not.toBeInTheDocument();

	for (const { title, place } of appearances) {
		await expect
			.element(screen.getByRole('link', { name: title, exact: true }))
			.toHaveAttribute('href', `/w/did%3Aplc%3Aharbour/play/${title}?from=2:${place.seq}`);
	}
});

// Leaving a World need not change its signed scene record. Neither that cast nor
// a delayed membership result from the previous visit should restore the shortcut.
it('keeps the admitted place but not the speaker after membership ends', async () => {
	const late = Promise.withResolvers<Response>();

	const reads = replies(
		Response.json({ status: 'member', membersOnly: false }),
		late.promise,
		Response.json({ status: 'outside' })
	);

	const screen = await render(Sheet, { data, params, form: null });
	const tab = screen.getByRole('button', { name: 'Scenes', exact: true });
	const back = screen.getByRole('button', { name: 'Biography', exact: true });
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await tab.click();
	await expect.element(write).toBeVisible();
	await back.click();
	await tab.click();
	await expect.poll(() => reads.length).toBe(2);
	await expect.element(write).not.toBeInTheDocument();
	await back.click();
	await tab.click();
	await expect.poll(() => reads.length).toBe(3);
	late.resolve(Response.json({ status: 'member', membersOnly: false }));
	await new Promise(requestAnimationFrame);
	await expect.element(write).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('link', { name: 'Pier', exact: true }))
		.toHaveAttribute('href', '/w/did%3Aplc%3Aharbour/play/Pier?from=2:0');
});

// A saved owner isn't the selected player. When they return, the World may
// already be archived even though its public page has not caught up.
it('discards the owner shortcut on account change and respects a live archive', async () => {
	const owner = { status: 'owner', membersOnly: false, members: [], invitations: [] };
	const reads = replies(Response.json(owner), Response.json({ ...owner, archived: true }));
	const screen = await render(Sheet, { data, params, form: null });
	await screen.getByRole('button', { name: 'Scenes', exact: true }).click();
	const write = screen.getByRole('link', { name: /Write as Sailor/ });
	await expect.element(write).toBeVisible();
	notifyAccounts([{ did: 'did:plc:bob', handle: 'bob.example.net' }, session]);
	await expect.element(write).not.toBeInTheDocument();
	expect(reads).toHaveLength(1);
	notifyAccounts([session]);
	await expect.poll(() => reads.length).toBe(2);
	await new Promise(requestAnimationFrame);
	await expect.element(write).not.toBeInTheDocument();
});
