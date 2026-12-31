import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_auth_getsession as getSession,
	at_motet_pilot_post as postRecord
} from '@motet/lexicons';
import {
	app,
	pds,
	collectBrowserErrors,
	expectedSetupResourceError,
	type BrowserErrors,
	type ProvisioningResource,
	projectionTimeout,
	interactionTimeout,
	uniqueLabel,
	signUp,
	signOut,
	signIn,
	createWorld,
	openPublicScene,
	admitFirstPost,
	post,
	postFeedback,
	sceneProjection,
	type Account,
	type World
} from './journey-support.js';

test.setTimeout(420_000);

// A broad allowance would hide outages, other resources, cursor reads, or reads after indexing.
test('setup diagnostics allow only exact pending World or scene 404s, never outages or pagination', () => {
	const actor = 'created-world.motet.test';
	const world: ProvisioningResource = { method: 'getWorld', actor };
	const source = `${app}/xrpc/at.motet.pilot.getWorld?actor=${actor}`;
	expect(expectedSetupResourceError(source, 404, world)).toBe(true);
	expect(expectedSetupResourceError(source, 500, world)).toBe(false);
	expect(expectedSetupResourceError(source, 502, world)).toBe(false);
	expect(
		expectedSetupResourceError(source, 404, { ...world, actor: 'another-world.motet.test' })
	).toBe(false);
	expect(expectedSetupResourceError(source, 404, null)).toBe(false);
	expect(expectedSetupResourceError(`${app}/favicon.ico`, 404, world)).toBe(false);
	expect(expectedSetupResourceError(`${pds}/favicon.ico`, 404, null)).toBe(true);
	expect(expectedSetupResourceError(`${pds}/favicon.ico`, 500, null)).toBe(false);

	const scene: ProvisioningResource = {
		method: 'getScene',
		actor: 'did:plc:world',
		scene: 'new-scene'
	};

	const params = new URLSearchParams({ actor: scene.actor, scene: scene.scene, limit: '100' });
	const sceneUrl = `${app}/xrpc/at.motet.pilot.getScene?${params}`;
	expect(expectedSetupResourceError(sceneUrl, 404, scene)).toBe(true);
	expect(expectedSetupResourceError(sceneUrl, 500, scene)).toBe(false);
	expect(expectedSetupResourceError(sceneUrl, 404, { ...scene, scene: 'another-scene' })).toBe(
		false
	);
	expect(
		expectedSetupResourceError(sceneUrl, 404, { ...scene, actor: 'did:plc:another-world' })
	).toBe(false);
	expect(expectedSetupResourceError(sceneUrl, 404, null)).toBe(false);
	expect(expectedSetupResourceError(`${sceneUrl}&cursor=0%3A1`, 404, scene)).toBe(false);
	expect(expectedSetupResourceError(sceneUrl.replace('limit=100', 'limit=50'), 404, scene)).toBe(
		false
	);
	expect(expectedSetupResourceError(`${sceneUrl}&scene=new-scene`, 404, scene)).toBe(false);
});

// Controlled responses exercise the CI race even when local indexing wins every real creation.
for (const method of ['getWorld', 'getScene'] as const) {
	test(`${method} setup allowance handles initial 404, rejects outages, and expires at first success`, async ({
		page
	}) => {
		const actor = 'did:plc:diagnostic-world';

		const params = new URLSearchParams(
			method === 'getWorld' ? { actor } : { actor, scene: 'new-scene', limit: '100' }
		);

		const source = `${app}/xrpc/at.motet.pilot.${method}?${params}`;
		const observed = collectBrowserErrors(page);
		let status = 404;

		await page.route(source, (route) =>
			route.fulfill({ status, contentType: 'application/json', body: '{}' })
		);
		await page.goto('/');

		if (method === 'getWorld') observed.worldProvisioning(actor);
		else observed.sceneProvisioning(actor, 'new-scene');

		async function readResource(): Promise<void> {
			await page.evaluate(async (url) => {
				await fetch(url);
			}, source);
			// A renderer round-trip drains console events from the completed fetch.
			await page.evaluate(() => undefined);
		}

		await readResource();
		expect(observed.errors).toEqual([]);
		status = 500;
		await readResource();
		expect(observed.errors).toHaveLength(1);
		expect(observed.errors[0]).toContain(source);
		status = 200;
		await readResource();
		status = 404;
		await readResource();
		expect(observed.errors).toHaveLength(2);
		expect(observed.errors[1]).toContain(source);
	});
}

type ExpectedPost = {
	uri: string;
	cid: string;
	body: string;
	seq: number;
};

type PublicScene = {
	owner: Account;
	world: World;
	scene: string;
	title: string;
	path: string;
	sceneUri: string;
	first: ExpectedPost;
};

async function revokeSession(page: Page): Promise<void> {
	const cookies = await page.context().cookies(app);
	expect(cookies.length, 'the owner must have a session before signing out').toBeGreaterThan(0);
	const cookie = cookies.map((entry) => `${entry.name}=${entry.value}`).join('; ');
	await signOut(page);

	const replay = await page.request.get(`${app}/xrpc/${getSession.GetSessionNsid}`, {
		headers: { cookie }
	});

	expect(
		replay.status(),
		'the previous session must be revoked, not merely removed from the browser'
	).toBe(401);
}

async function publicSceneFixture(page: Page, browserErrors: BrowserErrors): Promise<PublicScene> {
	const owner = await signUp(page);
	const world = await createWorld(page, undefined, browserErrors);
	const scene = await openPublicScene(page, world, owner, browserErrors);
	const admitted = await admitFirstPost(page, world, scene, owner);
	const title = await page.getByRole('heading', { level: 1 }).innerText();

	const body = await page
		.getByRole('region', { name: 'Admitted posts' })
		.getByRole('article')
		.locator('.m-post__body')
		.innerText();

	const path = new URL(page.url()).pathname;
	const projection = await sceneProjection(page, world, scene);
	await revokeSession(page);

	return {
		owner,
		world,
		scene,
		title,
		path,
		sceneUri: projection.scene.uri,
		first: { uri: admitted.uri, cid: admitted.cid, body, seq: 0 }
	};
}

async function expectScene(
	page: Page,
	fixture: PublicScene,
	expected: ExpectedPost[]
): Promise<void> {
	await expect(page).toHaveURL(`${app}${fixture.path}`);
	await expect(page).toHaveTitle(`${fixture.title} · Motet`);
	await expect(page.getByRole('heading', { name: fixture.title, exact: true })).toBeVisible();
	const cast = page.getByRole('region', { name: 'Cast' });
	await cast.locator('summary').click();
	await expect(cast.getByText(fixture.owner.did, { exact: true })).toBeVisible();
	await cast.locator('summary').click();
	const posts = page.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
	await expect(posts).toHaveCount(expected.length);

	for (const [index, entry] of expected.entries()) {
		const article = posts.nth(index);
		const account = article.locator('summary');
		const label = await account.innerText();
		expect([`@${fixture.owner.handle}`, `Player · ${fixture.owner.did.slice(-8)}`]).toContain(
			label
		);
		await expect(article).toHaveAccessibleName(`Post by ${label}`);
		await account.click();
		await expect(article.getByText(fixture.owner.did, { exact: true })).toBeVisible();
		await account.click();
		await expect(article.locator('.m-post__body')).toHaveText(entry.body);
		await expect(article.getByText(`Place ${entry.seq + 1}`, { exact: true })).toBeVisible();
		await expect(article.locator('img')).toHaveCount(0);
	}

	const projection = await sceneProjection(page, fixture.world, fixture.scene);
	expect(projection.world.did).toBe(fixture.world.did);
	expect(projection.scene.uri).toBe(fixture.sceneUri);
	expect(projection.posts, 'reloads and OAuth must not duplicate admitted posts').toHaveLength(
		expected.length
	);

	for (const [index, entry] of expected.entries()) {
		expect(entry.uri.startsWith(`at://${fixture.owner.did}/${postRecord.PostNsid}/`)).toBe(true);
		expect(projection.posts[index]).toMatchObject({
			uri: entry.uri,
			cid: entry.cid,
			author: fixture.owner.did,
			place: { seq: entry.seq },
			value: { body: entry.body }
		});
	}

	await expect(page.getByRole('alert')).toHaveCount(0);
}

async function expectAnonymousScene(page: Page): Promise<void> {
	const session = await page.request.get(`${app}/xrpc/${getSession.GetSessionNsid}`);
	expect(session.status(), 'the independent reader must not inherit the owner session').toBe(401);
	const compose = page.getByRole('region', { name: 'Write a post' });
	await expect(compose.getByText('Sign in to write a post.', { exact: true })).toBeVisible();
	await expect(compose.getByRole('link', { name: 'Sign in', exact: true })).toBeVisible();
	await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
	await expect(page.getByLabel('Posting as')).toHaveCount(0);
	await expect(page.getByRole('button', { name: 'Post', exact: true })).toHaveCount(0);
}

// A cookie-dependent public load, omitted post body, or stale hydration could
// hide an admitted post from an independent reader or expose posting controls.
test('anonymous readers navigate a public World and reload its exact admitted scene content without posting controls', async ({
	page,
	browser
}) => {
	const ownerErrors = collectBrowserErrors(page);
	const fixture = await publicSceneFixture(page, ownerErrors);
	const readerContext = await browser.newContext({ baseURL: app });

	try {
		const reader = await readerContext.newPage();
		const readerErrors = collectBrowserErrors(reader);
		const response = await reader.goto(`/w/${encodeURIComponent(fixture.world.did)}`);
		expect(response?.status(), 'the World must be public without the owner cookie').toBe(200);
		await expect(
			reader.getByRole('heading', { name: fixture.world.name, exact: true })
		).toBeVisible();
		await expect(reader.getByText(`@${fixture.world.handle}`, { exact: true })).toBeVisible();
		await reader.evaluate(() => document.fonts.ready);
		const tabs = reader.getByRole('navigation', { name: 'World', exact: true });
		const bounds = await tabs.boundingBox();
		await reader.getByRole('button', { name: 'World ID', exact: true }).click();
		await expect(reader.getByText(fixture.world.did, { exact: true })).toBeVisible();
		await expect(reader.getByRole('button', { name: 'Copy ID' })).toBeVisible();
		expect(await tabs.boundingBox()).toEqual(bounds);
		await reader.keyboard.press('Escape');
		await expect(reader.getByText(fixture.world.did, { exact: true })).not.toBeVisible();
		await expect(reader.getByRole('link', { name: 'Open scene', exact: true })).toHaveCount(0);
		await reader.getByRole('link', { name: 'Play', exact: true }).click();
		// Overview also has a Scenes section. Measure the new tabs, not the outgoing ones.
		await expect(
			reader.getByRole('heading', { level: 1, name: 'Scenes', exact: true })
		).toBeVisible();
		// A narrower list layout used to move the tabs away from the pointer.
		expect(await tabs.boundingBox()).toEqual(bounds);
		await expect(reader.getByRole('link', { name: 'Open scene', exact: true })).toHaveCount(0);
		await reader.getByRole('link', { name: `${fixture.title} open`, exact: true }).click();
		await expectScene(reader, fixture, [fixture.first]);
		await expectAnonymousScene(reader);
		await reader.reload();
		await expectScene(reader, fixture, [fixture.first]);
		await expectAnonymousScene(reader);
		expect(readerErrors.errors, 'public navigation and reload must have no browser errors').toEqual(
			[]
		);
		expect(ownerErrors.errors, 'real owner setup must have no browser errors').toEqual([]);
	} finally {
		await readerContext.close();
	}
});

// Losing the scene's returnTo during real PDS OAuth can strand the writer on
// the home page; a stale session can publish as a different DID after sign-in.
test('in-scene sign-in returns the anonymous reader to the exact scene and admits the owner next post', async ({
	page,
	browser
}) => {
	const ownerErrors = collectBrowserErrors(page);
	const fixture = await publicSceneFixture(page, ownerErrors);
	const readerContext = await browser.newContext({ baseURL: app });

	try {
		const reader = await readerContext.newPage();
		const readerErrors = collectBrowserErrors(reader);
		await reader.goto(fixture.path);
		await expectScene(reader, fixture, [fixture.first]);
		await expectAnonymousScene(reader);

		const signInLink = reader
			.getByRole('region', { name: 'Write a post' })
			.getByRole('link', { name: 'Sign in', exact: true });

		await expect(signInLink).toHaveAttribute(
			'href',
			`/sign-in?returnTo=${encodeURIComponent(fixture.path)}`
		);
		await signInLink.click();
		await expect(reader).toHaveURL(`${app}/sign-in?returnTo=${encodeURIComponent(fixture.path)}`);
		await signIn(reader, fixture.owner);
		await expect(reader).toHaveURL(`${app}${fixture.path}`, { timeout: interactionTimeout });
		await expectScene(reader, fixture, [fixture.first]);
		await expect(reader.getByRole('textbox', { name: 'Write a post' })).toBeEnabled();
		const body = `Owner after scene OAuth ${uniqueLabel('p')}`;
		const published = await post(reader, body);
		expect(['admitted', 'pending']).toContain(published.status);
		expect(published.uri).not.toBe(fixture.first.uri);
		await expect(postFeedback(reader)).toContainText('Admitted. Your post is now in the scene.', {
			timeout: projectionTimeout
		});
		const expected = [fixture.first, { uri: published.uri, cid: published.cid, body, seq: 1 }];
		await expectScene(reader, fixture, expected);
		await reader.reload();
		await expectScene(reader, fixture, expected);
		await revokeSession(reader);
		await reader.goto(fixture.path);
		await expectScene(reader, fixture, expected);
		await expectAnonymousScene(reader);
		expect(
			readerErrors.errors,
			'scene OAuth, posting and sign-out must have no browser errors'
		).toEqual([]);
		expect(ownerErrors.errors, 'real owner setup must have no browser errors').toEqual([]);
	} finally {
		await readerContext.close();
	}
});
