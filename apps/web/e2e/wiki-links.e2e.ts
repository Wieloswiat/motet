import { expect, test, type Page, type Request } from '@playwright/test';
import {
	at_motet_pilot_createpost as create,
	at_motet_pilot_getpublicprofile as profile,
	at_motet_pilot_search as search
} from '@motet/lexicons';
import {
	app,
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	openPublicScene,
	projectionTimeout,
	sceneProjection,
	signOut,
	signUp
} from './journey-support.js';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

const viewport = { width: 390, height: 844 };
const name = 'Hester Gull';
const label = 'lamplighter';

async function publishProfile(page: Page) {
	const { did, handle } = await signUp(page);
	await page.goto('/settings#profile');
	await page.getByLabel('Display name', { exact: true }).fill(name);
	await page.getByRole('button', { name: 'Save profile' }).click();
	await expect(page.getByRole('link', { name: 'View public profile' })).toBeVisible({
		timeout: interactionTimeout
	});
	await signOut(page);

	// The PDS write can finish before the handle and profile reach public search.
	const q = `@${handle}`;
	await expect
		.poll(
			async () => {
				const response = await page.request.get(`/xrpc/${search.SearchNsid}`, {
					params: { kind: 'people', q }
				});

				expect(response.status()).toBe(200);
				const { hits }: search.SearchOutput = await response.json();

				return hits.find((hit) => hit.author === did)?.title;
			},
			{ timeout: projectionTimeout }
		)
		.toBe(name);

	return { did, handle: q };
}

async function compose(page: Page, handle: string) {
	const composer = page.getByRole('dialog', { name: 'Public composer' });
	const draft = composer.getByRole('textbox', { name: 'Write a post' });
	const lookups: Request[] = [];
	const disclosures: string[] = [];

	function observe(request: Request) {
		const { pathname } = new URL(request.url());

		if (request.url().includes(label) || request.postData()?.includes(label))
			disclosures.push('draft');

		if (/\.(?:\w*member\w*|getProfile)$/i.test(pathname)) disclosures.push(pathname);

		if (
			pathname === `/xrpc/${search.SearchNsid}` ||
			pathname === `/xrpc/${profile.GetPublicProfileNsid}`
		)
			lookups.push(request);
	}

	page.on('request', observe);
	await draft.fill(`Raise a glass to the ${label}`);
	await draft.press('Control+Shift+ArrowLeft');
	await composer.getByRole('button', { name: 'Mention a player or character' }).click();
	const searchBox = composer.getByRole('combobox', { name: 'Search players' });
	await expect(searchBox).toHaveValue('');
	await searchBox.fill(handle);
	const player = composer.getByRole('option', { name });
	await expect(player).toContainText(handle);
	await player.click();
	await composer.getByRole('button', { name: 'Preview post' }).click();
	const preview = composer.getByRole('region', { name: 'Post preview' });
	await expect(preview.getByRole('link', { name: label, exact: true })).toBeVisible();
	page.off('request', observe);
	expect(disclosures).toEqual([]);
	expect(lookups.length).toBeGreaterThan(0);

	for (const request of lookups) {
		const headers = await request.allHeaders();
		const privateHeaders = ['cookie', 'authorization', 'x-motet-account'];
		expect(privateHeaders.filter((key) => key in headers)).toEqual([]);
		expect([undefined, `${app}/`]).toContain(headers.referer);
	}
}

// Using the writer's selection as a query leaks unpublished text. Resolving it
// again as a name at read time would strand the link or open the wrong player.
test('a mobile mention keeps the selected words private until posting and opens the chosen player, not the writer', async ({
	page,
	browser
}) => {
	test.setTimeout(180_000);
	const guest = await browser.newContext({ baseURL: app, viewport });

	try {
		const reader = await guest.newPage();
		const diagnostics = collectBrowserErrors(page);
		const guestErrors = collectBrowserErrors(reader);
		const [owner, player] = await Promise.all([signUp(page), publishProfile(reader)]);
		const world = await createWorld(page, undefined, diagnostics);
		const scene = await openPublicScene(page, world, owner, diagnostics);
		const url = page.url();
		await page.setViewportSize(viewport);
		await compose(page, player.handle);

		const [response] = await Promise.all([
			page.waitForResponse(`${app}/xrpc/${create.CreatePostNsid}`, { timeout: interactionTimeout }),
			page.getByRole('button', { name: 'Post', exact: true }).click()
		]);

		expect(response.status()).toBe(200);
		const post: create.CreatePostOutput = await response.json();
		await expect
			.poll(async () => (await sceneProjection(page, world, scene)).posts, {
				timeout: projectionTimeout
			})
			.toMatchObject([{ uri: post.uri, cid: post.cid, author: owner.did }]);

		let loads = 0;
		reader.on('request', (request) => {
			if (
				request.url().startsWith(`${app}/profile/`) ||
				request.url().startsWith(`${app}/xrpc/${profile.GetPublicProfileNsid}?`)
			)
				loads++;
		});
		await reader.goto(url);
		const admitted = reader.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
		await expect(admitted).toContainText(`Raise a glass to the ${label}`);
		const link = admitted.getByRole('link', { name: label, exact: true });
		await link.hover();
		await reader.mouse.down();
		await expect(link).toBeFocused();
		expect(loads, 'pointing at a name must not fetch the profile').toBe(0);
		await reader.mouse.up();
		await expect(reader).toHaveURL(`${app}/profile/${encodeURIComponent(player.did)}`);
		await expect(reader.getByRole('heading', { name, exact: true })).toBeVisible();
		await expect(reader.getByText(player.handle, { exact: true })).toBeVisible();
		expect(loads).toBeGreaterThan(0);
		expect(diagnostics.errors).toEqual([]);
		expect(guestErrors.errors).toEqual([]);
	} finally {
		await guest.close();
	}
});
