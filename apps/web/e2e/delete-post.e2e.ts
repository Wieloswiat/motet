import { expect, test } from '@playwright/test';
import {
	at_motet_pilot_deletepost as deletion,
	at_motet_pilot_getrecordversion as version,
	at_motet_pilot_post as record
} from '@motet/lexicons';
import {
	admitFirstPost,
	app,
	createWorld,
	interactionTimeout,
	openPublicScene,
	pds,
	post,
	projectionTimeout,
	sceneProjection,
	signUp,
	uniqueLabel
} from './journey-support.js';

test.setTimeout(420_000);

// A reader's cookie or a stale pin must not delete today's post. Hiding just the
// author's local article would leave the PDS, other readers and exact versions intact.
test('only the author can withdraw an exact public post and a lost reply stays uncertain', async ({
	page,
	browser
}) => {
	const author = await signUp(page);
	const world = await createWorld(page);
	const scene = await openPublicScene(page, world, author);
	const { uri, cid } = await admitFirstPost(page, world, scene, author);
	const otherText = `Another post ${uniqueLabel('p')}`;
	const other = await post(page, otherText);
	const articles = page.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
	await expect(articles).toHaveCount(2, { timeout: projectionTimeout });
	const endpoint = `${app}/xrpc/${deletion.DeletePostNsid}`;
	const versionUrl = `${app}/xrpc/${version.GetRecordVersionNsid}?${new URLSearchParams({ uri, cid })}`;

	const atHost = new URLSearchParams({
		repo: author.did,
		collection: record.PostNsid,
		rkey: uri.slice(uri.lastIndexOf('/') + 1)
	});

	const recordUrl = `${pds}/xrpc/com.atproto.repo.getRecord?${atHost}`;
	const context = await browser.newContext({ baseURL: app });

	try {
		const reader = await context.newPage();
		const visitor = await signUp(reader);
		await reader.goto(page.url());
		await expect(reader.getByText(otherText, { exact: true })).toBeVisible();
		await expect(reader.getByRole('button', { name: 'Delete post' })).toHaveCount(0);

		const denied = await reader.request.post(endpoint, {
			headers: { origin: app, 'X-Motet-Account': visitor.did },
			data: { uri, cid }
		});

		expect(denied.status()).toBe(401);

		const stale = await page.request.post(endpoint, {
			headers: { origin: app, 'X-Motet-Account': author.did },
			data: { uri, cid: other.cid }
		});

		expect(stale.status()).toBe(404);

		const first = articles.first();
		const trigger = first.getByRole('button', { name: 'Delete post', exact: true });
		const confirm = page.getByRole('dialog', { name: 'Delete your public post at place 1?' });
		await trigger.click();
		await expect(confirm).toHaveAccessibleDescription(/Public copies may remain/);
		await confirm.getByRole('button', { name: 'Cancel' }).click();
		await expect(trigger).toBeFocused();
		expect(await (await reader.request.get(recordUrl)).json()).toMatchObject({ uri, cid });
		expect((await reader.request.get(versionUrl)).status()).toBe(200);

		await trigger.click();
		await confirm.getByRole('button', { name: 'Delete post' }).click();
		await expect(first.getByRole('status')).toContainText(
			'Your account host no longer has this post',
			{ timeout: interactionTimeout }
		);
		expect(await (await reader.request.get(recordUrl)).json()).toMatchObject({
			error: 'RecordNotFound'
		});
		await expect
			.poll(async () => (await reader.request.get(versionUrl)).status(), {
				timeout: projectionTimeout
			})
			.toBe(404);
		await reader.reload();
		await expect(reader.getByRole('article')).toHaveCount(1);
		await expect(reader.getByRole('article')).toContainText(otherText);
		await expect(reader.getByRole('article')).toContainText('Place 2');

		await page.route(endpoint, async (route) => {
			const response = await route.fetch();
			expect(response.status()).toBe(200);
			await route.abort();
		});
		const second = articles.filter({ hasText: otherText });
		await second.getByRole('button', { name: 'Delete post', exact: true }).click();
		await page
			.getByRole('dialog', { name: 'Delete your public post at place 2?' })
			.getByRole('button', { name: 'Delete post' })
			.click();
		await expect(second.getByRole('alert')).toContainText('Could not confirm deletion', {
			timeout: interactionTimeout
		});
		await expect
			.poll(async () => (await sceneProjection(reader, world, scene)).posts, {
				timeout: projectionTimeout
			})
			.toHaveLength(0);
	} finally {
		await context.close();
	}
});
