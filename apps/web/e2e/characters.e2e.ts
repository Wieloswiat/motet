import { expect, test } from '@playwright/test';
import { at_motet_pilot_getpubliccharacter as get } from '@motet/lexicons';
import { app, interactionTimeout, projectionTimeout, signUp } from './journey-support.js';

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
	await expect(page.getByRole('heading', { name: 'Tern', exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
	const stale = await page.context().newPage();
	await stale.goto(page.url());
	await stale.getByRole('button', { name: 'Delete card' }).click();

	await page.getByRole('button', { name: 'Edit card' }).click();
	await name.fill('Sparrow');
	await page.getByLabel('Summary (optional)').fill('First mate');
	await page.getByRole('button', { name: 'Publish changes' }).click();
	await expect(page.getByRole('heading', { name: 'Sparrow', exact: true })).toBeVisible({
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
