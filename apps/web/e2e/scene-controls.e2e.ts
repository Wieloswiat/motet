import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_getscenecontrols as controls,
	at_motet_pilot_setscenecast as setCast,
	at_motet_pilot_closescene as closeScene
} from '@motet/lexicons';
import {
	app,
	interactionTimeout,
	projectionTimeout,
	signUp,
	createWorld,
	openPublicScene,
	post,
	sceneProjection
} from './journey-support.js';

test.setTimeout(420_000);

// Losing a successful response must not mint a new operation or refresh its
// compare-and-swap CID. That would conflict with the write already accepted.
async function loseFirstResponse(page: Page, nsid: string): Promise<() => number> {
	let firstBody: string | null = null;
	let attempts = 0;
	await page.route(`**/xrpc/${nsid}`, async (route) => {
		const body = route.request().postData();
		attempts += 1;

		if (attempts === 1) firstBody = body;
		else
			expect(body, 'retry must preserve the whole request, including op and swapRecord').toBe(
				firstBody
			);
		const response = await route.fetch();
		expect(response.status(), 'the real mutation must succeed before its response is lost').toBe(
			200
		);

		if (attempts === 1) await route.abort();
		else await route.fulfill({ response });
	});

	return () => attempts;
}

// A leaked role heuristic would expose controls to outsiders. A new op on retry
// would duplicate/conflict; saving just the DID would lose the selected role.
test('only authorized readers control scenes, and lost cast/close responses retry without duplicating changes or allowing closed-scene posting', async ({
	page,
	browser
}) => {
	const owner = await signUp(page);
	await page.goto('/characters');
	await page.getByLabel('Name', { exact: true }).fill('Maren');
	await page.getByRole('button', { name: 'Publish character' }).click();
	await expect(page.getByRole('heading', { name: 'Maren', exact: true, level: 1 })).toBeVisible({
		timeout: interactionTimeout
	});
	const character = `at://${owner.did}/at.motet.pilot.character/${new URL(page.url()).pathname.split('/').at(-1)}`;
	const world = await createWorld(page);
	const scene = await openPublicScene(page, world, owner);
	const path = new URL(page.url()).pathname;
	const outsiderContext = await browser.newContext({ baseURL: app });

	try {
		const outsider = await outsiderContext.newPage();
		await outsider.goto(path);
		await expect(outsider.getByRole('button', { name: 'Edit cast', exact: true })).toHaveCount(0);
		await expect(outsider.getByRole('button', { name: 'Close scene', exact: true })).toHaveCount(0);
		const account = await signUp(outsider);
		const pathToGrants = `/xrpc/${controls.GetSceneControlsNsid}`;

		const answered = outsider.waitForResponse(
			(response) => new URL(response.url()).pathname === pathToGrants
		);

		await outsider.goto(path);
		const refusal = await answered;
		expect(refusal.request().headers()['x-motet-account']).toBe(account.did);
		expect([200, 403]).toContain(refusal.status());

		if (refusal.ok()) expect(await refusal.json()).toMatchObject({ setCast: false, close: false });
		await expect(outsider.getByRole('button', { name: 'Edit cast', exact: true })).toHaveCount(0);
		await expect(outsider.getByRole('button', { name: 'Close scene', exact: true })).toHaveCount(0);

		await page.setViewportSize({ width: 360, height: 800 });
		const release = Promise.withResolvers<void>();

		const lookup = page.waitForRequest(
			(request) => new URL(request.url()).pathname === pathToGrants
		);

		await page.route(
			`**${pathToGrants}?*`,
			async (route) => {
				await release.promise;
				await route.continue();
			},
			{ times: 1 }
		);
		await page.reload();
		await lookup;
		const editor = page.getByRole('textbox', { name: 'Write a post' });
		await editor.fill('A note while the World host answers');
		await expect(page.getByRole('button', { name: 'Edit cast' })).toHaveCount(0);
		release.resolve();
		await expect(page.getByRole('button', { name: 'Edit cast' })).toBeVisible();
		await expect(editor).toHaveValue('A note while the World host answers');
		await editor.clear();
		const castAttempts = await loseFirstResponse(page, setCast.SetSceneCastNsid);
		await page.getByRole('button', { name: 'Edit cast', exact: true }).click();
		await page.getByRole('button', { name: 'My characters' }).click();
		await page.getByRole('button', { name: /Maren/ }).click();
		expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
			360
		);
		await page.getByLabel('Add cast member').fill(`@${account.handle}`);
		await page.getByRole('button', { name: 'Check account' }).click();
		await expect(page.getByRole('status').filter({ hasText: account.did })).toBeVisible();
		await page.getByRole('button', { name: 'Save cast', exact: true }).click();
		await expect(page.getByRole('alert')).toContainText('Retry', { timeout: interactionTimeout });
		await expect(page.getByLabel('Add cast member')).toBeDisabled();
		await expect(page.getByRole('button', { name: 'Post', exact: true })).toBeDisabled();
		await page.getByRole('button', { name: 'Retry scene change', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Cast updated.' })).toBeVisible({
			timeout: projectionTimeout
		});
		expect(castAttempts()).toBe(2);
		await page
			.getByRole('region', { name: 'Cast', exact: true })
			.locator('details')
			.filter({ hasText: account.did })
			.locator('summary')
			.click();
		await expect(
			page
				.getByRole('region', { name: 'Cast', exact: true })
				.getByText(account.did, { exact: true })
		).toBeVisible();
		expect((await sceneProjection(page, world, scene)).scene.value).toMatchObject({
			cast: expect.arrayContaining([owner.did, account.did]),
			characters: [character]
		});

		const role = page
			.getByRole('region', { name: 'Cast', exact: true })
			.getByRole('link', { name: 'Maren' });

		await expect(role).toBeVisible();
		await expect(page.getByRole('combobox', { name: 'Character', exact: true })).toHaveValue(
			character
		);
		// Assignment alone doesn't put this card in the World directory. Before the
		// first post, another reader must still be able to open the exact card.
		await outsider.reload();
		await outsider
			.getByRole('region', { name: 'Cast', exact: true })
			.getByRole('link', { name: 'Maren' })
			.click();
		await expect(outsider.getByRole('heading', { name: 'Maren', exact: true })).toBeVisible();
		await outsider.getByRole('button', { name: 'View record' }).click();
		await expect(outsider.getByText(character, { exact: true })).toBeVisible();
		await outsider.goto(path);

		const ic = await post(page, 'I step aboard.');
		await expect(page.getByRole('article').getByRole('link', { name: 'Maren' })).toBeVisible({
			timeout: projectionTimeout
		});
		expect((await sceneProjection(page, world, scene)).posts[0]).toMatchObject({
			uri: ic.uri,
			cid: ic.cid,
			author: owner.did,
			value: { character, register: 'in-character' }
		});

		// OOC never carries the chosen role. Removing the last assignment must
		// not quietly credit that previous character on the next narration either.
		const lane = page.getByRole('combobox', { name: 'Posting as' });

		async function playerPost(text: string, register: string) {
			await lane.selectOption(register);
			const receipt = await post(page, text);
			const article = page.getByRole('article').filter({ hasText: text });
			await expect(article).toBeVisible({ timeout: projectionTimeout });
			await expect(article.getByRole('link', { name: 'Maren' })).toHaveCount(0);
			const projection = await sceneProjection(page, world, scene);
			const entry = projection.posts.find(({ uri }) => uri === receipt.uri);
			expect(entry).toMatchObject({
				author: owner.did,
				cid: receipt.cid,
				value: { register, body: text }
			});
			expect(entry?.value).not.toHaveProperty('character');
		}

		await playerPost('Back on Friday.', 'out-of-character');
		await lane.selectOption('in-character');
		await expect(page.getByRole('combobox', { name: 'Character', exact: true })).toHaveValue(
			character
		);

		await page.unroute(`**/xrpc/${setCast.SetSceneCastNsid}`);
		await page.getByRole('button', { name: 'Edit cast', exact: true }).click();
		await page.getByRole('button', { name: /Remove .* from cast/ }).click();
		await page.getByRole('button', { name: /Remove Maren from/ }).click();
		await page.getByRole('button', { name: 'Save cast', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Cast updated.' })).toBeVisible({
			timeout: projectionTimeout
		});
		await expect(
			page
				.getByRole('region', { name: 'Cast', exact: true })
				.getByText(account.did, { exact: true })
		).toHaveCount(0);
		expect((await sceneProjection(page, world, scene)).scene.value).toMatchObject({
			cast: [owner.did]
		});
		await expect(role).toHaveCount(0);
		await expect(page.getByRole('button', { name: 'Choose character' })).toBeVisible();
		await expect(page.getByRole('article').getByRole('link', { name: 'Maren' })).toBeVisible();

		await playerPost('The ship sails at dawn.', 'in-character');

		const closeAttempts = await loseFirstResponse(page, closeScene.CloseSceneNsid);
		await page.getByRole('button', { name: 'Close scene', exact: true }).click();
		await page.getByRole('button', { name: 'Confirm close', exact: true }).click();
		await expect(page.getByRole('alert')).toContainText('Retry', { timeout: interactionTimeout });
		await page.getByRole('button', { name: 'Retry scene change', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Scene closed.' })).toBeVisible({
			timeout: projectionTimeout
		});
		expect(closeAttempts()).toBe(2);
		expect((await sceneProjection(page, world, scene)).scene.value).toMatchObject({
			state: 'closed'
		});
		await page.reload();
		await expect(
			page.getByText('This scene is closed. New posts are not accepted.', { exact: true })
		).toBeVisible();
		await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
		await expect(page.getByRole('button', { name: 'Post', exact: true })).toHaveCount(0);
		await outsider.reload();
		await expect(
			outsider.getByText('This scene is closed. New posts are not accepted.', { exact: true })
		).toBeVisible();
	} finally {
		await outsiderContext.close();
	}
});
