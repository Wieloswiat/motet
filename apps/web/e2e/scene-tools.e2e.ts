import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_characterreview as review,
	at_motet_pilot_createcharacter as create,
	at_motet_pilot_listworldcharacters as directory,
	at_motet_pilot_managecharacter as listing,
	at_motet_pilot_scenetools as tools
} from '@motet/lexicons';
import {
	app,
	createWorld,
	interactionTimeout,
	inviteToScene,
	openPublicScene,
	post,
	projectionTimeout,
	sceneProjection,
	signUp
} from './journey-support.js';
import { attachRoll, expectWorldRoll } from './roll-support.js';

// Even a public scene can have unpublished assignments and requests.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

const npc = 'Harbour pilot';
const roll = { count: 2, sides: 6, modifier: 3 };
const panel = 'NPCs and roll requests';
const endpoint = `${app}/xrpc/${tools.SceneToolsNsid}`;

function headers(actor: string) {
	return { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': actor };
}

async function approvedCard(page: Page, actor: string, world: string) {
	await page.goto('/characters');
	await page.getByLabel('Name', { exact: true }).fill(npc);

	const [created] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${create.CreateCharacterNsid}`, {
			timeout: interactionTimeout
		}),
		page.getByRole('button', { name: 'Publish character' }).click()
	]);

	expect(created.status()).toBe(200);
	const { rkey, cid }: create.CreateCharacterOutput = await created.json();
	await expect(page.getByRole('heading', { name: npc, level: 1 })).toBeVisible({
		timeout: interactionTimeout
	});

	const listed = await page.request.post(`/xrpc/${listing.ManageCharacterNsid}`, {
		headers: headers(actor),
		data: { actor, world, author: actor, rkey, action: 'add', op: crypto.randomUUID() }
	});

	expect(listed.status()).toBe(200);

	// Both the World listing and the card submitted for review must reach the public index.
	const { listingCid }: listing.ManageCharacterOutput = await listed.json();
	await expect
		.poll(
			async () => {
				const result = await page.request.get(`/xrpc/${directory.ListWorldCharactersNsid}`, {
					params: { world, author: actor, rkey }
				});

				if (result.status() === 404) return null;
				expect(result.status()).toBe(200);
				const cards: directory.ListWorldCharactersOutput = await result.json();

				return cards.characters;
			},
			{ timeout: projectionTimeout }
		)
		.toMatchObject([{ listingCid, card: { cid } }]);

	const pin = { author: actor, id: rkey, cid };

	async function decide(action: string, version?: string): Promise<review.CharacterReviewOutput> {
		const response = await page.request.post(`/xrpc/${review.CharacterReviewNsid}`, {
			headers: headers(actor),
			data: {
				actor,
				world,
				membersOnly: false,
				action,
				...(version && { op: crypto.randomUUID(), version }),
				...(action !== 'list' && action !== 'enable' && pin)
			}
		});

		expect(response.status(), action).toBe(200);

		return response.json();
	}

	const current = await decide('list');
	const enabled = await decide('enable', current.version);
	const requested = await decide('request', enabled.version);
	const approved = await decide('approve', requested.version);

	return { rkey, retire: () => decide('retire', approved.version) };
}

async function apply(page: Page, actor: string, button: string) {
	const [response] = await Promise.all([
		page.waitForResponse(endpoint, { timeout: interactionTimeout }),
		page.getByRole('button', { name: button, exact: true }).click()
	]);

	expect(response.status(), button).toBe(200);
	expect(response.headers()['cache-control']).toBe('private, no-store');
	expect(await response.request().headerValue('X-Motet-Account')).toBe(actor);
	const status: tools.SceneToolsOutput = await response.json();
	expect(status.actor).toBe(actor);
	const input: tools.SceneToolsInput = response.request().postDataJSON();

	return { input, status };
}

// Replaying a successful assignment after revocation must not bring it back.
// A matching ordinary throw must leave the request open for the player's explicit answer.
test('only the chosen post answers the request, and retiring the NPC preserves its byline', async ({
	page: owner,
	browser
}) => {
	test.setTimeout(420_000);
	const context = await browser.newContext({ baseURL: app });

	try {
		const player = await context.newPage();
		const [host, guest] = await Promise.all([signUp(owner), signUp(player)]);
		const world = await createWorld(owner);
		const scene = await openPublicScene(owner, world, host);
		const url = owner.url();
		await inviteToScene(owner, player, guest, world.did);
		const card = await approvedCard(owner, host.did, world.did);
		await owner.goto(url);
		await apply(owner, host.did, panel);
		const controls = owner.getByRole('region', { name: panel });
		const target = controls.getByLabel('Cast player');

		async function assign() {
			await target.selectOption(guest.did);
			await controls.getByLabel('Approved NPC').selectOption(card.rkey);

			return apply(owner, host.did, 'Assign NPC');
		}

		const first = await assign();
		await target.selectOption(guest.did);
		await apply(owner, host.did, 'Revoke NPC');

		const replay = await owner.request.post(endpoint, {
			headers: headers(host.did),
			data: first.input
		});

		expect([200, 403, 409]).toContain(replay.status());

		if (replay.ok()) {
			const current: tools.SceneToolsOutput = await replay.json();
			expect(current.grants).toHaveLength(0);
		}

		expect((await apply(owner, host.did, 'Refresh tools')).status.grants).toHaveLength(0);
		const second = await assign();
		expect(second.status.grants[0].grant).not.toBe(first.status.grants[0].grant);
		await target.selectOption(guest.did);
		await controls.getByLabel('Dice to request').fill(String(roll.count));
		await controls.getByLabel('Sides per die').fill(String(roll.sides));
		await controls.getByLabel('Add to roll').fill(String(roll.modifier));
		const asked = await apply(owner, host.did, 'Request roll');
		expect(asked.status.prompts).toMatchObject([{ target: guest.did, roll }]);

		await player.goto(url);
		await attachRoll(player, roll);
		const ordinary = await post(player, 'I check the wind.');
		const posts = async () => (await sceneProjection(owner, world, scene)).posts;
		await expect
			.poll(posts, { timeout: projectionTimeout })
			.toMatchObject([{ cid: ordinary.cid, author: guest.did, roll }]);
		await player.reload();
		await player.getByLabel('Posting as').selectOption({ label: 'In character' });
		const choices = await apply(player, guest.did, panel);
		expect(choices.status.prompts).toEqual(asked.status.prompts);
		expect(choices.status.cards).toBeUndefined();
		await player.getByRole('button', { name: `Use NPC: ${npc}` }).click();
		await player.getByRole('button', { name: /^Use roll:/ }).click();
		const reply = await post(player, 'I guide the ship through the shoals.');
		await expect
			.poll(posts, { timeout: projectionTimeout })
			.toMatchObject([
				{ cid: ordinary.cid },
				{ cid: reply.cid, author: guest.did, npcName: npc, answeredRoll: true, roll }
			]);

		await player.reload();
		const remaining = await apply(player, guest.did, panel);
		expect(remaining.status.prompts).toHaveLength(0);
		expect(remaining.status.grants).toEqual(second.status.grants);
		await player.getByLabel('Posting as').selectOption({ label: 'In character' });
		await player.getByRole('button', { name: `Use NPC: ${npc}` }).click();
		const composer = player.getByRole('dialog', { name: 'Public composer' });
		const selected = composer.getByText(`NPC · ${npc}`, { exact: true });
		await expect(selected).toBeVisible();
		await card.retire();
		const refreshed = await apply(player, guest.did, 'Refresh tools');
		expect(refreshed.status.grants).toHaveLength(0);
		await expect(player.getByText('No NPCs or roll requests available.')).toBeVisible();
		await expect(selected).toHaveCount(0);
		await expect(player.getByRole('button', { name: `Use NPC: ${npc}` })).toHaveCount(0);

		await owner.reload();
		const articles = owner.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
		await expect(articles).toHaveCount(2);
		const [plain, answer] = await posts();
		expect(plain.npcName).toBeUndefined();
		expect(plain.answeredRoll).toBeUndefined();
		await expectWorldRoll(articles.first(), roll, plain.roll);
		await expect(articles.last().getByText('NPC', { exact: true })).toBeVisible();
		await expect(articles.last().getByText(npc, { exact: true })).toBeVisible();
		await expect(articles.last().getByText('Requested roll', { exact: true })).toBeVisible();
		await expectWorldRoll(articles.last(), roll, answer.roll, 'Requested roll');
	} finally {
		await context.close();
	}
});
