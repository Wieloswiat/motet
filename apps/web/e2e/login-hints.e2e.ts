import { expect, test, type Page, type Request } from '@playwright/test';
import { at_motet_pilot_getpublicprofile as profile } from '@motet/lexicons';
import {
	app,
	currentSession,
	interactionTimeout,
	pds,
	projectionTimeout,
	signOut,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

const hints = `${app}/oauth/sign-in-hints`;
const other = { did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb', handle: 'mirabell.bsky.social' };

async function publishProfile(page: Page, account: Account, displayName: string) {
	await page.goto('/settings#profile');
	await page.getByLabel('Display name', { exact: true }).fill(displayName);
	await page.getByRole('button', { name: 'Save profile' }).click();
	await expect(page.getByRole('link', { name: 'View public profile' })).toBeVisible({
		timeout: interactionTimeout
	});
	await signOut(page);

	// The PDS can confirm the edit before Tap delivers the profile and handle.
	await expect
		.poll(
			async () => {
				const response = await page.request.get(`${app}/xrpc/${profile.GetPublicProfileNsid}`, {
					params: { author: account.did }
				});

				if (response.status() === 404) return null;
				expect(response.status()).toBe(200);

				return response.json();
			},
			{ timeout: projectionTimeout }
		)
		.toMatchObject({ handle: account.handle, profile: { displayName } });
}

async function openLogin(page: Page, identifier: string, returnTo: string) {
	// Never let a mistaken choice send the local OAuth client to a real provider.
	await page.route(
		(url) => url.origin !== app && url.origin !== pds,
		(route) => route.abort()
	);
	await page.route(`${app}/oauth/sign-in`, async (route) => {
		expect(route.request().postDataJSON()).toEqual({ identifier, returnTo });
		await route.continue();
	});
	await page.context().addCookies([{ url: app, name: 'reader', value: 'browser-only' }]);
	await page.goto(`/sign-in?returnTo=${encodeURIComponent(returnTo)}`);

	return page.getByRole('combobox', { name: 'Your handle' });
}

async function anonymousSearch(request: Request) {
	const body: { source: string; query: string } = request.postDataJSON();
	const headers = await request.allHeaders();
	expect(request.url()).toBe(hints);
	expect(Object.keys(body).sort()).toEqual(['query', 'source']);
	expect(headers.cookie).toBeUndefined();
	expect(headers.authorization).toBeUndefined();
	expect(headers['x-motet-account']).toBeUndefined();
	expect([undefined, `${app}/`]).toContain(headers.referer);

	return body;
}

// A delayed directory could replace the highlighted player, or attach a private
// destination to a public lookup. Only Continue should send it with the chosen handle.
test('a signed-out player can choose their published Motet profile over a Bluesky namesake', async ({
	page
}) => {
	const account = await signUp(page);
	const prefix = `Mira${uniqueLabel('b')}`;
	const displayName = `${prefix} Bell`;
	await publishProfile(page, account, displayName);
	await page.setViewportSize({ width: 360, height: 740 });
	const returnTo = '/settings?from=private-invitation#account';
	const field = await openLogin(page, account.handle, returnTo);
	const bluesky = Promise.withResolvers<void>();
	await page.route(`${hints}**`, async (route) => {
		const { source, query } = await anonymousSearch(route.request());
		expect(query).toBe(prefix.toLowerCase());

		if (source === 'motet') return route.continue();
		expect(source).toBe('bluesky');
		await bluesky.promise;
		await route.fulfill({ json: [{ ...other, displayName }] });
	});

	await field.fill(`@${prefix}`);
	const player = page.getByRole('option', { name: account.handle });
	await expect(player).toContainText(displayName);
	await field.press('ArrowUp');
	await expect(player).toHaveAttribute('aria-selected', 'true');
	bluesky.resolve();
	await expect(page.getByRole('option', { name: other.handle })).toContainText(displayName);
	await expect(player).toBeInViewport();
	expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
	await field.press('Enter');
	await expect(field).toHaveValue(account.handle);
	await expect(field).toBeFocused();
	await expect(page.getByRole('listbox')).toHaveCount(0);
	await field.press('Enter');
	await expect(page).toHaveURL((url) => url.origin === pds && url.pathname === '/oauth/authorize');
	await page.getByLabel('Password', { exact: true }).fill(account.password);
	await page.getByRole('button', { name: 'Continue', exact: true }).click();
	const allow = page.getByRole('button', { name: `Allow as @${account.handle}`, exact: true });
	const settings = page.getByRole('region', { name: 'Account', exact: true });
	await expect(allow.or(settings)).toBeVisible({ timeout: interactionTimeout });

	if (await allow.isVisible()) await allow.click();
	await expect(page).toHaveURL(`${app}${returnTo}`);
	await expect(settings).toContainText(account.did);
	expect((await currentSession(page)).did).toBe(account.did);
});

// An old match arriving after an edit must not consume Enter or redirect sign-in,
// even if neither directory can confirm the new handle.
test('a late suggestion cannot replace a typed handle during a directory outage', async ({
	page
}) => {
	const account = await signUp(page);
	await signOut(page);
	const field = await openLogin(page, account.handle, '/play/continue?consentAttempt=private');
	const delayed = Promise.withResolvers<void>();
	const release = Promise.withResolvers<void>();
	await page.route(`${hints}**`, async (route) => {
		const { query, source } = await anonymousSearch(route.request());
		expect(['mira', account.handle]).toContain(query);

		if (query === 'mira' && source === 'bluesky') {
			delayed.resolve();
			await release.promise;
			await route.fulfill({ json: [other] });
		} else {
			expect(source, 'a local .test handle must stay on Motet').toBe('motet');
			await route.fulfill({ status: 503 });
		}
	});
	await field.fill('mira');
	await delayed.promise;
	await field.press('ArrowDown');
	await expect(page.getByRole('option', { selected: true })).toHaveCount(1);
	await field.fill(account.handle);
	release.resolve();
	await expect(page.getByRole('status').filter({ hasText: /unavailable/ })).toBeVisible();
	await expect(page.getByRole('option')).toHaveCount(0);
	await field.press('Enter');
	await expect(page).toHaveURL((url) => url.origin === pds && url.pathname === '/oauth/authorize');
	await expect(page.getByLabel('Password', { exact: true })).toBeVisible();
});
