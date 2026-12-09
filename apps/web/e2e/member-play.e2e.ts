import { randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { expect, test, type Page } from '@playwright/test';
import {
	app,
	interactionTimeout,
	pds,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';
import { consent, toBackup, toDetails } from './members-world-support.js';

const enabled = process.env.MOTET_E2E_MEMBERS_PLAY === 'enabled';
const play = `${app}/play/continue`;
const bridge = '/xrpc/at.motet.pilot.memberSceneContinuation';
const status = '/xrpc/at.motet.pilot.getMemberSceneContinuation';
const open = '/xrpc/at.motet.pilot.openAndSelectMemberScene';
const read = '/xrpc/at.motet.pilot.readMemberScene';
const putSpaceRecord = 'com.atproto.space.putRecord';
const tenor = 'https://tenor.motet.test';

// Auth callbacks, backup material and private Scene data are not trace artifacts.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

function watch(page: Page) {
	const urls: URL[] = [];
	const counts = new Map<string, number>();

	page.on('request', (request) => {
		const url = new URL(request.url());
		urls.push(url);

		if (url.origin === app && request.method() === 'POST')
			counts.set(url.pathname, (counts.get(url.pathname) ?? 0) + 1);
	});

	return { urls, count: (path: string) => counts.get(path) ?? 0 };
}

async function createMembersWorld(page: Page, account: Account): Promise<string> {
	await toDetails(page, account);
	await toBackup(page, `${uniqueLabel('m')}.motet.test`);
	const passphrase = `owner-backup-${randomBytes(12).toString('hex')}`;

	await page.getByLabel('Choose a backup passphrase').fill(passphrase);
	const download = page.waitForEvent('download');

	await page.getByRole('button', { name: 'Download backup' }).click();
	const path = await (await download).path();

	if (!path) throw new Error('Backup was not downloaded');

	const { worldDid }: { worldDid: string } = JSON.parse(await readFile(path, 'utf8'));

	await page.getByLabel('Backup file').setInputFiles(path);
	await page.getByLabel('Backup passphrase', { exact: true }).fill(passphrase);
	await page.getByRole('button', { name: 'Verify backup' }).click();
	await page.getByRole('button', { name: 'Ask for approval', exact: true }).click();
	await consent(page, account, true);
	await page.getByRole('button', { name: 'Finish creating World' }).click();
	await expect(page.getByRole('heading', { name: 'World created' })).toBeVisible({
		timeout: interactionTimeout
	});

	return worldDid;
}

async function signMemberIntoRoster(
	page: Page,
	owner: Account,
	world: string,
	member: string
): Promise<void> {
	// Use the owner's real PDS service signature and the hosted Space's writer, not a row fixture.
	const session = await page.request.post(`${pds}/xrpc/com.atproto.server.createSession`, {
		data: { identifier: owner.handle, password: owner.password }
	});

	expect(session.status()).toBe(200);
	const { accessJwt }: { accessJwt: string } = await session.json();

	const auth = await page.request.get(`${pds}/xrpc/com.atproto.server.getServiceAuth`, {
		headers: { authorization: `Bearer ${accessJwt}` },
		params: {
			aud: `${world}#motet_tenor`,
			lxm: putSpaceRecord,
			exp: Math.floor(Date.now() / 1000) + 45
		}
	});

	expect(auth.status()).toBe(200);
	const { token }: { token: string } = await auth.json();
	const collection = 'group.opensocial.membership';

	const result = await page.request.post(`${tenor}/xrpc/${putSpaceRecord}`, {
		headers: { authorization: `Bearer ${token}` },
		data: {
			repo: world,
			space: `at:space/${world}/group.opensocial.members/self`,
			collection,
			rkey: member,
			record: {
				$type: collection,
				member,
				roles: ['motet-world-member'],
				createdAt: new Date().toISOString()
			}
		}
	});

	expect(result.status(), 'the real host must admit the signed membership change').toBe(200);
}

async function reviewScene(page: Page, title: string, cast: string): Promise<void> {
	await page
		.getByRole('button', { name: 'Open a scene', exact: true })
		.click({ timeout: interactionTimeout });
	await page.getByLabel('Scene title').fill(title);
	await page.getByLabel('Cast members (optional)').fill(cast);
	await page.getByRole('button', { name: 'Review scene' }).click();
	await expect(page.getByRole('heading', { name: 'Review your scene' })).toBeFocused({
		timeout: interactionTimeout
	});
}

async function checkKnownWorld(page: Page, world: string): Promise<void> {
	await page.getByLabel('World DID', { exact: true }).fill(world);
	await page.getByRole('button', { name: 'Check member access', exact: true }).click();
}

async function approveSceneRead(page: Page, account: Account): Promise<void> {
	await page.getByRole('button', { name: 'View scene', exact: true }).click();
	await expect(page.getByRole('button', { name: 'Allow scene reading' })).toBeVisible();
	await page.getByRole('button', { name: 'Allow scene reading' }).click();
	await consent(page, account, true, '/play/continue', false);
}

// When disabled, even direct navigation cannot turn a misleading query hint into a private action.
test('member play off keeps the regular World lookup and rejects private entry', async ({
	page
}) => {
	test.skip(enabled, 'The controlled lane explicitly enables member play.');
	const account = await signUp(page);

	expect(account.handle).toBeTruthy();
	const observed = watch(page);

	await page.goto('/');
	await page.getByRole('button', { name: 'Find a World' }).click();
	await expect(page.getByLabel('World handle or DID')).toBeVisible();
	await expect(page.getByRole('link', { name: 'Open with member access' })).toHaveCount(0);
	const landing = await page.goto('/play/continue?consent=granted');

	expect(landing?.status()).toBe(404);
	expect(observed.urls.some((url) => [bridge, status, open, read].includes(url.pathname))).toBe(
		false
	);
});

// The actual opener and the roster member each need their own exact Scene access.
// A reload or provider callback must not create anything or load the chosen Scene on its own.
test('an owner opens a scene and a different member can find and explicitly read it', async ({
	page: alice,
	browser
}) => {
	test.skip(!enabled, 'Needs the real controlled member play runtime.');
	test.setTimeout(360_000);

	const aliceRequests = watch(alice);
	const aliceAccount = await signUp(alice);
	const world = await createMembersWorld(alice, aliceAccount);

	const bobContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	try {
		const bob = await bobContext.newPage();
		const bobRequests = watch(bob);
		const bobAccount = await signUp(bob);
		const title = `A scene for members ${uniqueLabel('s')}`;

		await signMemberIntoRoster(alice, aliceAccount, world, bobAccount.did);
		await alice.getByRole('button', { name: 'Open World', exact: true }).click();
		await reviewScene(alice, title, bobAccount.did);
		await alice.reload();
		await expect(alice.getByRole('button', { name: 'Open World', exact: true })).toBeVisible();
		expect(aliceRequests.count(open)).toBe(0);
		await expect(alice.getByText(title, { exact: true })).toHaveCount(0);
		await alice.getByRole('button', { name: 'Open World', exact: true }).click();
		await reviewScene(alice, title, bobAccount.did);
		await alice.getByRole('button', { name: 'Open scene', exact: true }).click();
		await expect(alice.getByRole('heading', { name: 'Scene opened' })).toBeFocused({
			timeout: interactionTimeout
		});
		expect(aliceRequests.count(open)).toBe(1);
		await alice.getByRole('link', { name: 'Continue to scene' }).click();
		await expect(alice).toHaveURL(play);
		expect(aliceRequests.count(read)).toBe(0);
		await alice.getByRole('button', { name: 'Cancel request' }).click();
		await expect(alice.getByLabel('World DID')).toBeVisible();

		await bob.goto('/');
		await bob.getByRole('button', { name: 'Find a World' }).click();
		await bob.getByRole('link', { name: 'Open with member access' }).click();
		await expect(bob).toHaveURL(play);
		await checkKnownWorld(bob, world);
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, false, '/play/continue');
		await expect(bob.getByRole('status')).toHaveText('Approval didn’t complete.');
		await expect(bob.getByRole('link', { name: 'Back to Home' })).toBeVisible();
		expect(bobRequests.count(read)).toBe(0);

		await checkKnownWorld(bob, world);
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, true, '/play/continue');
		await expect(bob.getByRole('button', { name: 'View scene', exact: true })).toHaveCount(0);
		await checkKnownWorld(bob, world);
		await expect(bob.getByRole('heading', { name: 'World scenes' })).toBeFocused();
		await expect(bob.getByText('Member access confirmed.', { exact: true })).toBeVisible();
		await expect(bob.getByText(title, { exact: true })).toHaveCount(0);
		const staleTab = await bobContext.newPage();

		await staleTab.goto(play);
		await expect(staleTab.getByRole('button', { name: 'Cancel request' })).toBeVisible();
		await approveSceneRead(bob, bobAccount);

		const staleCancel = staleTab.waitForResponse(
			(response) => response.url() === `${app}${bridge}`
		);

		await staleTab.getByRole('button', { name: 'Cancel request' }).click();
		expect((await staleCancel).status()).toBe(404);
		await staleTab.close();
		await bob.reload();
		await expect(bob.getByRole('button', { name: 'View scene', exact: true })).toBeVisible();
		expect(bobRequests.count(read)).toBe(0);

		const released = bob.waitForResponse((response) => response.url() === `${app}${read}`, {
			timeout: interactionTimeout
		});

		await bob.getByRole('button', { name: 'View scene', exact: true }).press('Enter');
		const readable = await released;

		expect(readable.status()).toBe(200);
		expect(readable.headers()['cache-control']).toBe('private, no-store');

		const foreign = await alice.request.post(`${app}${read}`, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin' },
			data: { id: readable.request().postDataJSON().id }
		});

		expect(foreign.status(), 'another live cookie cannot exercise this reader choice').toBe(404);
		expect(foreign.headers()['cache-control']).toBe('private, no-store');
		expect('title' in (await foreign.json())).toBe(false);
		await expect(bob.getByRole('heading', { name: title, exact: true })).toBeFocused({
			timeout: interactionTimeout
		});
		await expect(bob.getByRole('region', { name: 'Admitted posts' })).toContainText(
			'No posts have been admitted yet.'
		);
		await expect(bob).toHaveURL(play);
		expect(bobRequests.count(read)).toBe(1);
		expect(bobRequests.count(open)).toBe(0);
		expect(await bob.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);

		const saved = await bob.evaluate(() => ({
			local: Object.entries(localStorage),
			tab: Object.entries(sessionStorage)
		}));

		for (const secret of [world, title]) {
			expect(JSON.stringify(saved).includes(secret)).toBe(false);
			expect(
				bobRequests.urls.some(
					(url) => url.href.includes(secret) || url.href.includes(encodeURIComponent(secret))
				)
			).toBe(false);
		}

		expect(
			bobRequests.urls.some((url) =>
				/\/w\/|\/xrpc\/at\.motet\.pilot\.(getWorld|listScenes|getScene|createPost)$/.test(
					url.pathname
				)
			)
		).toBe(false);
		// A second Scene prevents an unnamed single choice, not World entry.
		await alice.goto('/new-world');
		await alice.getByRole('button', { name: 'Open World', exact: true }).click();
		await reviewScene(alice, `A second scene ${uniqueLabel('s')}`, bobAccount.did);
		await alice.getByRole('button', { name: 'Open scene', exact: true }).click();
		await expect(alice.getByRole('link', { name: 'Continue to scene' })).toBeVisible({
			timeout: interactionTimeout
		});
		await alice.getByRole('link', { name: 'Continue to scene' }).click();
		await expect(alice.getByRole('button', { name: 'View scene', exact: true })).toBeVisible();

		await bob.getByRole('button', { name: 'Back to scenes' }).click();
		await bob.getByRole('button', { name: 'Cancel request' }).click();
		await checkKnownWorld(bob, world);
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, true, '/play/continue');
		await checkKnownWorld(bob, world);
		await expect(bob.getByText('Member access confirmed.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(
			bob.getByText(
				'This directory found more than one scene. They can’t be selected individually here.'
			)
		).toBeVisible();
		await expect(bob.getByRole('button', { name: 'View scene', exact: true })).toHaveCount(0);
		await bob.getByRole('link', { name: 'Back to Home' }).click();
		await expect(bob.getByText('No recent Worlds yet.')).toBeVisible();
	} finally {
		await bobContext.close();
	}
});
