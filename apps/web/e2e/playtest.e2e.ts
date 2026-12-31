import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_createcharacter as create,
	at_motet_pilot_listworldcharacters as directory,
	at_motet_pilot_openscene as opening
} from '@motet/lexicons';
import {
	accountMenuButton,
	app,
	createWorld,
	interactionTimeout,
	post,
	projectionTimeout,
	sceneProjection,
	signUp,
	type World
} from './journey-support.js';

// On a disposable motet.test stack with open signup and the web upstream stopped:
// pnpm --filter @motet/web exec playwright test e2e/playtest.e2e.ts --workers=1 --retries=0
// Keep credentials, invitations and appointments out of browser artifacts.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

type Player = { page: Page; did: string };

type Card = { player: Player; name: string; uri: string };

type Scene = { world: World; scene: string; url: string };

function worldPath(world: World) {
	return `/w/${encodeURIComponent(world.did)}`;
}

async function invite(owner: Player, world: World, players: Player[]) {
	const { page } = owner;
	await page.goto(`${worldPath(world)}/members`);

	for (const { did } of players) {
		if (did === owner.did) continue;
		await page.getByLabel('Player handle or DID', { exact: true }).fill(did);
		await page.getByRole('button', { name: 'Invite player', exact: true }).click();
		const entry = page.getByRole('listitem').filter({ hasText: did });
		await expect(entry.getByRole('button', { name: 'Cancel invitation' })).toBeVisible({
			timeout: interactionTimeout
		});
	}
}

async function accept(page: Page, world: World) {
	await page.goto(`${worldPath(world)}/members`);
	await page.getByRole('button', { name: 'Accept invitation' }).click();
	await expect(page.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
}

async function appoint(owner: Page, world: World, scenes: Player, lore: Player) {
	await owner.goto(`${worldPath(world)}/manage`);
	await owner.getByRole('button', { name: 'GM desk', exact: true }).click();
	await owner.getByRole('button', { name: 'Manage co-GMs' }).click();
	const panel = owner.getByRole('region', { name: 'Co-GMs', exact: true });

	for (const [member, duty] of [
		[scenes, /^Scenes/],
		[lore, /^Lore/]
	] as const) {
		await panel.getByLabel('Choose a member').selectOption(member.did);
		await panel.getByRole('checkbox', { name: duty }).check();
		await panel.getByRole('button', { name: 'Review changes' }).click();
		await panel.getByRole('button', { name: 'Confirm duties' }).click();
		await expect(owner.getByText('GM duties saved.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
	}
}

async function publish(player: Player, world: World, name: string): Promise<Card> {
	const { page, did } = player;
	await page.goto(`${worldPath(world)}/characters/new`);
	await page.getByLabel('Name', { exact: true }).fill(name);

	const [response] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${create.CreateCharacterNsid}`, {
			timeout: interactionTimeout
		}),
		page.getByRole('button', { name: 'Publish character' }).click()
	]);

	expect(response.status()).toBe(200);
	const { uri, rkey }: create.CreateCharacterOutput = await response.json();
	expect(uri).toBe(`at://${did}/at.motet.pilot.character/${rkey}`);
	// The form shows the published name even if the separate listing failed.
	await expect(page).toHaveURL((url) => url.pathname === `/characters/${rkey}`, {
		timeout: interactionTimeout
	});

	return { player, name, uri };
}

async function castFor(world: World, players: Player[], names: string[]) {
	const cards = await Promise.all(players.map((player, i) => publish(player, world, names[i])));
	// The picker's first page must include all five cards before the opener loads it.
	await expect
		.poll(
			async () => {
				const response = await players[0].page.request.get(
					`/xrpc/${directory.ListWorldCharactersNsid}`,
					{ params: { world: world.did } }
				);

				expect(response.status()).toBe(200);
				const { characters }: directory.ListWorldCharactersOutput = await response.json();

				return characters.map(({ card }) => card.uri).sort();
			},
			{ timeout: projectionTimeout }
		)
		.toEqual(cards.map(({ uri }) => uri).sort());

	return cards;
}

async function visitPlay(page: Page, url: string) {
	await page.goto(url);
	// Scene forms can be visible before they accept input.
	await expect(accountMenuButton(page)).toBeEnabled();
}

async function submitScene({ page, did }: Player, title: string) {
	await page.getByLabel('Scene title').fill(title);

	const [response] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${opening.OpenSceneNsid}`, { timeout: interactionTimeout }),
		page.getByRole('button', { name: 'Open scene', exact: true }).click()
	]);

	expect(await response.request().headerValue('X-Motet-Account')).toBe(did);

	return response;
}

async function checkLoreOnly(player: Player, world: World) {
	const { page } = player;
	await page.goto(`${worldPath(world)}/manage`);
	await expect(page.getByRole('link', { name: 'Open Lore', exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
	await expect(page.getByRole('link', { name: 'Open scene', exact: true })).toHaveCount(0);
	// A bookmarked form must not borrow this co-GM's Scenes appointment in the other World.
	await visitPlay(page, `${worldPath(world)}/play/new`);
	const refused = await submitScene(player, 'Wrong table');
	expect(refused.status()).toBe(403);
	await expect(page.getByText('You cannot open a scene in this World.')).toBeVisible();
}

async function open(player: Player, world: World, title: string, cards: Card[]): Promise<Scene> {
	const { page } = player;
	await visitPlay(page, `${worldPath(world)}/play/new`);
	const cast = page.getByRole('region', { name: 'Cast', exact: true });
	await cast.getByRole('button', { name: 'World characters', exact: true }).click();

	for (const { name } of cards) {
		await cast
			.getByRole('button')
			.filter({ has: page.getByText(name, { exact: true }) })
			.click();
	}

	const response = await submitScene(player, title);
	expect(response.status()).toBe(200);
	const { scene, cid }: opening.OpenSceneOutput = await response.json();
	await expect(page.getByRole('heading', { name: title, level: 1, exact: true })).toBeVisible({
		timeout: projectionTimeout
	});
	const projected = await sceneProjection(page, world, scene);
	expect(projected.scene).toMatchObject({
		cid,
		value: {
			cast: expect.arrayContaining(cards.map(({ player }) => player.did)),
			characters: expect.arrayContaining(cards.map(({ uri }) => uri))
		}
	});

	return { world, scene, url: page.url() };
}

function articles(page: Page) {
	return page.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
}

async function speak(stage: Scene, card: Card, place: number, body: string) {
	const { page, did } = card.player;
	await visitPlay(page, stage.url);
	await expect(page.getByRole('combobox', { name: 'Character', exact: true })).toHaveValue(
		card.uri
	);
	const receipt = await post(page, body);
	expect(['admitted', 'pending']).toContain(receipt.status);
	const entry = articles(page).nth(place - 1);
	await expect(entry).toContainText(body, { timeout: projectionTimeout });
	await expect(entry.getByRole('link', { name: card.name, exact: true })).toBeVisible();
	await expect(entry).toContainText(`Place ${place}`);
	const { posts } = await sceneProjection(page, stage.world, stage.scene);
	expect(posts).toHaveLength(place);
	expect(posts[place - 1]).toMatchObject({
		place: { epoch: 1, seq: place - 1 },
		author: did,
		uri: receipt.uri,
		cid: receipt.cid,
		value: { character: card.uri, register: 'in-character', body }
	});
}

async function save(page: Page) {
	const last = articles(page).last();
	await last.getByRole('button', { name: 'Save place' }).click();
	await expect(last.getByRole('button', { name: 'Place saved' })).toBeVisible();
}

// A duty keyed only by player leaks across Worlds. A counter keyed only by World
// mixes concurrent scenes. A bookmark keyed by title resumes the wrong speaker.
test('five players keep duties, ten speakers and reading places separate across two Worlds', async ({
	browser
}) => {
	test.setTimeout(180_000);

	const contexts = await Promise.all(
		Array.from({ length: 5 }, () => browser.newContext({ baseURL: app }))
	);

	try {
		const players = await Promise.all(
			contexts.map(async (context) => {
				const page = await context.newPage();
				const { did } = await signUp(page);

				return { page, did };
			})
		);

		expect(new Set(players.map(({ did }) => did)).size).toBe(5);
		const [alice, bob, cara, dan, eve] = players;
		const [coast, hills] = await Promise.all([createWorld(alice.page), createWorld(bob.page)]);
		await Promise.all([invite(alice, coast, players), invite(bob, hills, players)]);
		await Promise.all(
			players.map(async (player) => {
				if (player !== alice) await accept(player.page, coast);

				if (player !== bob) await accept(player.page, hills);
			})
		);
		await Promise.all([appoint(alice.page, coast, cara, dan), appoint(bob.page, hills, dan, cara)]);
		await Promise.all([checkLoreOnly(cara, hills), checkLoreOnly(dan, coast)]);
		const sailors = await castFor(coast, players, ['Mara', 'Gull', 'Tern', 'Skye', 'Reed']);
		const riders = await castFor(hills, players, ['Rowan', 'Aster', 'Ash', 'Briar', 'Flint']);
		const [mara, gull, tern, skye, reed] = sailors;
		const [rowan, aster, ash, briar, flint] = riders;
		const title = 'The midnight watch';

		const [pier, pass, boat] = await Promise.all([
			open(cara, coast, title, sailors),
			open(dan, hills, title, riders),
			open(alice, coast, 'In the harbour', [mara, gull])
		]);

		// Wait for each round's admitted versions, not a particular interleaving across scenes.
		await Promise.all([
			speak(pier, reed, 1, 'I light the beacon.'),
			speak(pass, briar, 1, 'I follow the trail.'),
			speak(boat, mara, 1, 'I weigh anchor.')
		]);
		await save(eve.page);
		await Promise.all([
			speak(pier, tern, 2, 'I watch the tide.'),
			speak(pass, flint, 2, 'I check the map.'),
			speak(boat, gull, 2, 'I take the helm.')
		]);
		await Promise.all([
			speak(pier, mara, 3, 'I hail the lookout.'),
			speak(pass, aster, 3, 'I saddle the horse.')
		]);
		await Promise.all([
			speak(pier, gull, 4, 'I lower the rope.'),
			speak(pass, rowan, 4, 'I scout ahead.')
		]);
		await Promise.all([
			speak(pier, skye, 5, 'I catch the rope.'),
			speak(pass, ash, 5, 'I reach the summit.')
		]);

		const reader = eve.page;
		await visitPlay(reader, pass.url);
		await expect(articles(reader)).toHaveCount(5);
		await save(reader);
		await reader.goto('/');
		const shelf = reader.getByRole('region', { name: 'Continue', exact: true });
		const later = shelf.getByRole('link', { name: /Resume at place 1/ });
		const caughtUp = shelf.getByRole('link', { name: /Resume at place 5/ });
		await expect(later).toContainText(coast.name);
		await expect(later).toContainText('Later posts');
		await expect(caughtUp).toContainText(hills.name);
		await expect(caughtUp).toContainText('Saved place');
		await later.click();
		await expect(reader).toHaveURL(
			(url) => url.origin + url.pathname === pier.url && url.searchParams.get('from') === '1:0'
		);
		await expect(
			articles(reader).first().getByRole('button', { name: 'Place saved' })
		).toBeVisible();
		await expect(articles(reader).last()).toContainText('I catch the rope.');
	} finally {
		await Promise.all(contexts.map((context) => context.close()));
	}
});
