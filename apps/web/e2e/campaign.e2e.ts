import { expect, test } from '@playwright/test';
import { attachRoll, expectWorldRoll } from './roll-support.js';
import {
	app,
	createWorld,
	interactionTimeout,
	openPublicScene,
	post,
	projectionTimeout,
	sceneProjection,
	signUp,
	uniqueLabel
} from './journey-support.js';

// A cast entry alone isn't membership. A stale browser must not retain admission after
// removal, and a resumed draft must speak as the player's chosen character.
test('an invited player resumes a draft and contributes one attributed post before removal', async ({
	page: owner,
	browser
}) => {
	test.setTimeout(420_000);
	const host = await signUp(owner);
	const world = await createWorld(owner);
	const scene = await openPublicScene(owner, world, host);
	const sceneUrl = owner.url();

	const playerContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	try {
		const player = await playerContext.newPage();
		const account = await signUp(player);
		const name = `Arden ${uniqueLabel('c')}`;
		await player.getByRole('button', { name: 'Account menu' }).click();
		await player
			.getByRole('dialog', { name: 'Account', exact: true })
			.getByRole('link', { name: 'Characters', exact: true })
			.click();
		await player.getByLabel('Name', { exact: true }).fill(name);
		await player.getByRole('button', { name: 'Publish character' }).click();
		await expect(player.getByRole('heading', { name, exact: true, level: 1 })).toBeVisible({
			timeout: interactionTimeout
		});
		const key = new URL(player.url()).pathname.split('/').at(-1);
		const character = `at://${account.did}/at.motet.pilot.character/${key}`;

		await owner.getByRole('button', { name: 'Edit cast', exact: true }).click();
		await owner.getByLabel('Add cast member').fill(account.did);
		await owner.getByRole('button', { name: 'Save cast', exact: true }).click();
		await expect(owner.getByRole('status').filter({ hasText: 'Cast updated.' })).toBeVisible({
			timeout: projectionTimeout
		});
		const members = `/w/${encodeURIComponent(world.did)}/members`;
		await owner.goto(members);
		await owner.getByLabel('Player handle or DID', { exact: true }).fill(`@${account.handle}`);
		await owner.getByRole('button', { name: 'Check account' }).click();
		await owner.getByRole('button', { name: 'Invite player' }).click();
		await expect(owner.getByRole('button', { name: 'Cancel invitation' })).toBeVisible();
		await player.goto(members);
		await player.getByRole('button', { name: 'Accept invitation' }).click();
		await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible();
		await player.goto(sceneUrl);
		await player.getByRole('button', { name: 'Choose character' }).click();
		const speaker = player.getByLabel('Character', { exact: true });
		await speaker.selectOption({ label: name });
		const message = `I follow the *path*. ${uniqueLabel('p')}`;
		const editor = player.getByRole('textbox', { name: 'Write a post' });
		await editor.fill(message);
		const request = { count: 2, sides: 6, modifier: 3 };
		await attachRoll(player, request);
		await player.getByRole('button', { name: 'Save draft' }).click();
		await expect(player.getByRole('button', { name: 'Discard saved copy' })).toBeVisible();
		await player.reload();
		await expect(editor).toHaveValue('');
		await player.getByRole('button', { name: 'Resume draft' }).click();
		await expect(editor).toHaveValue(message);
		await expect(speaker).toHaveValue(character);
		await expect(player.getByText('2d6+3', { exact: true })).toBeVisible();
		const result = await post(player, message);
		expect(['admitted', 'pending']).toContain(result.status);
		await expect
			.poll(async () => (await sceneProjection(owner, world, scene)).posts, {
				timeout: projectionTimeout
			})
			.toMatchObject([
				{
					author: account.did,
					cid: result.cid,
					characterName: name,
					value: { character, body: message, roll: request },
					roll: request
				}
			]);
		await expect(editor).toHaveValue('', { timeout: projectionTimeout });
		await player.reload();
		await expect(player.getByRole('button', { name: 'Resume draft' })).toHaveCount(0);
		const article = player.getByRole('article', { name: `Post by @${account.handle}` });
		await expect(article).toContainText(name);
		const projection = await sceneProjection(owner, world, scene);
		await expectWorldRoll(article, request, projection.posts[0].roll);
		await article.getByRole('button', { name: 'Preview Typst' }).click();
		await expect(
			article.getByRole('region', { name: 'Typst preview' }).locator('strong')
		).toHaveText('path', { timeout: interactionTimeout });
		await article.getByRole('button', { name: 'Save place' }).click();
		await expect(article.getByRole('button', { name: 'Place saved' })).toBeVisible();
		await player.goto('/');
		await player.getByRole('link', { name: /Resume at place 1/ }).click();
		await expect(article.locator('.m-post__body strong')).toHaveText('path');
		await expect(article).toContainText(message.replace('*path*', 'path'));

		await owner.getByRole('button', { name: 'Refresh membership' }).click();
		await owner.getByRole('button', { name: 'Remove member' }).click();
		await owner.getByRole('button', { name: 'Confirm removal' }).click();
		await expect(owner.getByText('Players · 0', { exact: true })).toBeVisible();
		const refused = await post(player, 'After removal');
		expect(['pending', 'refused']).toContain(refused.status);
		await expect(player.getByRole('status').filter({ hasText: 'Refused: Forbidden' })).toBeVisible({
			timeout: interactionTimeout
		});
		const after = await sceneProjection(owner, world, scene);
		expect(after.posts).toHaveLength(1);
		expect(after.posts[0].roll).toEqual(projection.posts[0].roll);
	} finally {
		await playerContext.close();
	}
});
