import { expect, test } from '@playwright/test';
import {
	at_motet_pilot_createcharacter as create,
	at_motet_pilot_getpubliccharacter as get
} from '@motet/lexicons';
import {
	app,
	createWorld,
	interactionTimeout,
	openPublicScene,
	post,
	projectionTimeout,
	sceneProjection,
	signUp
} from './journey-support.js';

// A stale tab must not delete a newer edit. Reading an archived version instead of
// the current record would leave the public card visible after a confirmed deletion.
test('only the current character can be deleted and public readers see its latest text until removal', async ({
	page,
	browser
}) => {
	test.setTimeout(360_000);
	const account = await signUp(page);
	await page.goto('/characters');
	const name = page.getByLabel('Name', { exact: true });
	await name.fill('Tern');
	await page.getByRole('button', { name: 'Publish character' }).click();
	await expect(page.getByRole('heading', { name: 'Tern', exact: true, level: 1 })).toBeVisible({
		timeout: interactionTimeout
	});
	const stale = await page.context().newPage();
	await stale.goto(page.url());
	await stale.getByRole('button', { name: 'Delete card' }).click();

	await page.getByRole('button', { name: 'Edit card' }).click();
	await name.fill('Sparrow');
	await page.getByLabel('Summary (optional)').fill('First mate');
	await page.getByRole('button', { name: 'Publish changes' }).click();
	await expect(page.getByRole('heading', { name: 'Sparrow', exact: true, level: 1 })).toBeVisible({
		timeout: interactionTimeout
	});
	await stale.getByRole('button', { name: 'Confirm deletion' }).click();
	await expect(stale.getByRole('alert')).toContainText('changed or was deleted', {
		timeout: interactionTimeout
	});
	await stale.close();

	const rkey = new URL(page.url()).pathname.split('/').at(-1);

	if (!rkey) throw new Error('Missing character key');
	const reader = await browser.newContext({ baseURL: app, viewport: { width: 360, height: 740 } });

	try {
		const current = () =>
			reader.request.get(`/xrpc/${get.GetPublicCharacterNsid}`, {
				params: { author: account.did, rkey }
			});

		await expect
			.poll(
				async () => {
					const response = await current();

					if (response.status() === 404) return null;
					expect(response.status()).toBe(200);

					return response.json();
				},
				{ timeout: projectionTimeout }
			)
			.toMatchObject({ name: 'Sparrow', summary: 'First mate' });
		const visitor = await reader.newPage();
		const href = await page.getByRole('link', { name: 'Public view' }).getAttribute('href');

		if (!href) throw new Error('Missing public character link');
		await visitor.goto(href);
		await expect(visitor.getByRole('heading', { name: 'Sparrow', exact: true })).toBeVisible();
		await expect(visitor.getByText('First mate', { exact: true })).toBeVisible();
		await expect(visitor.getByText(account.did, { exact: true })).toBeVisible();
		await expect(visitor.getByRole('link', { name: 'Manage card' })).toHaveCount(0);
		await page.getByRole('button', { name: 'Delete card' }).click();
		await page.getByRole('button', { name: 'Confirm deletion' }).click();
		await expect(page.getByText('No public characters yet.')).toBeVisible({
			timeout: interactionTimeout
		});
		await expect
			.poll(async () => (await current()).status(), { timeout: projectionTimeout })
			.toBe(404);
		expect((await visitor.reload())?.status()).toBe(404);
	} finally {
		await reader.close();
	}
});

// Losing the scene on the way back from publication could silently post as the player.
// A local preview could also hide a missing portrait from everyone except the author.
test('a speaker chosen on a new card survives reload and links readers to the public portrait', async ({
	page,
	browser
}) => {
	test.setTimeout(420_000);
	const owner = await signUp(page);
	const world = await createWorld(page);
	const scene = await openPublicScene(page, world, owner);
	const sceneUrl = page.url();
	const title = await page.getByRole('heading', { level: 1 }).innerText();
	const viewport = { width: 390, height: 844 };
	await page.setViewportSize(viewport);
	await page.getByRole('link', { name: 'Create a character' }).click();
	const name = 'Rowan';
	await page.getByLabel('Name', { exact: true }).fill(name);

	const png = await page.evaluate(() => {
		const canvas = document.createElement('canvas');
		canvas.width = 48;
		canvas.height = 64;
		const pen = canvas.getContext('2d');

		if (!pen) throw new Error('Canvas unavailable');
		pen.fillStyle = 'teal';
		pen.fillRect(0, 0, canvas.width, canvas.height);

		return canvas.toDataURL().split(',')[1];
	});

	await page.getByLabel('Portrait', { exact: true }).setInputFiles({
		name: 'portrait.png',
		mimeType: 'image/png',
		buffer: Buffer.from(png, 'base64')
	});
	await page.getByRole('button', { name: 'Review character' }).click();
	await expect(page.getByRole('article').locator('img')).toBeVisible();

	const [published] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${create.CreateCharacterNsid}`, {
			timeout: interactionTimeout
		}),
		page.getByRole('button', { name: 'Publish character' }).click()
	]);

	expect(published.status()).toBe(200);
	const card: create.CreateCharacterOutput = await published.json();
	expect(card.uri).toBe(`at://${owner.did}/at.motet.pilot.character/${card.rkey}`);
	await page.getByRole('link', { name: `Write as ${name}` }).click({ timeout: interactionTimeout });
	const speaker = page.getByRole('combobox', { name: 'Character', exact: true });
	await expect(speaker).toHaveValue(card.uri);
	await page.reload();
	await expect(speaker).toHaveValue(card.uri);

	const body = 'I take the long road.';
	const composer = page.getByRole('dialog', { name: 'Public composer' });
	await composer.getByRole('textbox', { name: 'Write a post' }).fill(body);
	await composer.getByRole('button', { name: 'Preview Typst' }).click();
	await expect(composer.getByRole('region', { name: 'Typst preview' })).toContainText(body, {
		timeout: interactionTimeout
	});
	const result = await post(page, body);
	expect(['admitted', 'pending']).toContain(result.status);
	await expect
		.poll(async () => (await sceneProjection(page, world, scene)).posts, {
			timeout: projectionTimeout
		})
		.toMatchObject([
			{
				uri: result.uri,
				cid: result.cid,
				author: owner.did,
				characterName: name,
				value: { character: card.uri, body, register: 'in-character' }
			}
		]);

	// A stale cursor could hide the card, and a bare key could open another account’s
	// editor. Returning through the public sheet must start an empty post as this card.
	const settings = await page.context().newPage();
	await settings.setViewportSize(viewport);
	await settings.goto(`/w/${encodeURIComponent(world.did)}/settings?cursor=unrelated`);
	const pin = new URLSearchParams({ author: owner.did, world: world.did });
	await expect(settings.getByRole('link', { name: /Manage card/ })).toHaveAttribute(
		'href',
		`/characters/${card.rkey}?${pin}`
	);
	const sheet = settings.getByRole('link', { name: /^Rowan/ });
	await sheet.scrollIntoViewIfNeeded();
	await expect(sheet.locator('img')).toHaveJSProperty('naturalWidth', 48);
	await sheet.click();
	await settings.getByRole('button', { name: 'Scenes', exact: true }).click();
	await settings.getByRole('link', { name: /^Write as Rowan/ }).click();
	await expect(settings.getByRole('combobox', { name: 'Character', exact: true })).toHaveValue(
		card.uri
	);
	await expect(settings.getByRole('textbox', { name: 'Write a post' })).toHaveValue('');
	await settings.close();

	const reader = await browser.newContext({ baseURL: app, viewport });

	try {
		const visitor = await reader.newPage();
		await visitor.goto(sceneUrl);
		const article = visitor.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
		await expect(article.getByText(body, { exact: true })).toBeVisible();
		const header = article.locator('header');
		await header.locator('summary').click();
		await expect(header.getByText(owner.did, { exact: true })).toBeVisible();
		await header.getByRole('link', { name, exact: true }).click();
		await expect(visitor.getByRole('heading', { name, exact: true })).toBeVisible();
		const portrait = visitor.getByRole('article').locator('img');
		await expect(portrait).toBeVisible();
		await expect(portrait).toHaveJSProperty('naturalWidth', 48);
		await visitor.getByRole('button', { name: 'View record' }).click();
		await expect(visitor.getByText(card.uri, { exact: true })).toBeVisible();
		await expect(visitor.getByText(card.cid, { exact: true })).toBeVisible();
		await visitor.getByRole('button', { name: 'Scenes', exact: true }).click();
		await expect(visitor.getByRole('link', { name: title })).toBeVisible();
		await expect(visitor.getByRole('link', { name: /Write as/ })).toHaveCount(0);
	} finally {
		await reader.close();
	}
});
