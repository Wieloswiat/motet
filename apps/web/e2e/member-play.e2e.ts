import { expect, test, type Page } from '@playwright/test';
import { app, interactionTimeout, signUp, uniqueLabel } from './journey-support.js';
import { consent } from './members-world-support.js';
import {
	approveSceneRead,
	selectListedWorld,
	checkKnownWorld,
	createMembersWorld,
	reviewScene,
	joinByInvitation,
	assertMemberPlayAvailable,
	memberPlayStage,
	observeMemberPlay
} from './member-play-support.js';

const enabled = process.env.MOTET_E2E_MEMBERS_PLAY === 'enabled';
const play = `${app}/play/continue`;
const bridge = '/xrpc/at.motet.pilot.memberSceneContinuation';
const status = '/xrpc/at.motet.pilot.getMemberSceneContinuation';
const open = '/xrpc/at.motet.pilot.openAndSelectMemberScene';
const read = '/xrpc/at.motet.pilot.readMemberScene';
const list = '/xrpc/at.motet.pilot.listMemberWorlds';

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
	await expect(page.getByRole('heading', { name: 'Browse Worlds', level: 1 })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Your Worlds and invitations' })).toHaveCount(0);
	const landing = await page.goto('/play/continue?consent=granted');

	expect(landing?.status()).toBe(404);
	expect(
		observed.urls.some((url) => [bridge, status, open, read, list].includes(url.pathname))
	).toBe(false);
});

// The actual opener and the roster member each need their own exact Scene access.
// A reload or provider callback must not create anything or load the chosen Scene on its own.
test('an owner opens a scene and a different member can find and explicitly read it', async ({
	page: alice,
	browser
}, info) => {
	test.skip(!enabled, 'Needs the real controlled member play runtime.');
	test.setTimeout(360_000);

	const aliceRequests = watch(alice);
	memberPlayStage(info, 'Sign in owner and verify the controlled AppView');
	observeMemberPlay(alice, info);
	const aliceAccount = await signUp(alice);

	await assertMemberPlayAvailable(alice, info, process.env.MOTET_E2E_MEMBERS_POST === 'enabled');
	memberPlayStage(info, 'Create a World with approved member access');
	const world = await createMembersWorld(alice, aliceAccount);

	const bobContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	try {
		const bob = await bobContext.newPage();
		const bobRequests = watch(bob);
		memberPlayStage(info, 'Sign in a separate member and verify the controlled AppView');
		observeMemberPlay(bob, info);

		const bobAccount = await signUp(bob);
		await assertMemberPlayAvailable(bob, info, process.env.MOTET_E2E_MEMBERS_POST === 'enabled');
		const title = `A scene for members ${uniqueLabel('s')}`;

		memberPlayStage(info, 'Invite a player and accept with their own account');
		await joinByInvitation(alice, bob, world, bobAccount);
		expect(bobRequests.count(list)).toBe(1);
		expect(bobRequests.count(bridge)).toBe(0);
		expect(bobRequests.count(read)).toBe(0);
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

		memberPlayStage(info, 'Check roster from a known World and exercise denial then approval');
		await bob.goto('/');
		await bob.getByRole('link', { name: 'Browse all Worlds' }).click();
		await expect(bob.getByRole('heading', { name: 'Browse Worlds', level: 1 })).toBeVisible();
		await bob.getByRole('link', { name: 'Your Worlds and invitations' }).click();
		await expect(bob).toHaveURL(play);
		await checkKnownWorld(bob, world, 'consent-required', bobAccount);
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, false, '/play/continue');
		await expect(bob.getByRole('status')).toHaveText('Approval didn’t complete.');
		await expect(bob.getByRole('link', { name: 'Back to Home' })).toBeVisible();
		expect(bobRequests.count(read)).toBe(0);

		await checkKnownWorld(bob, world, 'consent-required');
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, true, '/play/continue');
		await expect(bob.getByRole('button', { name: 'View scene', exact: true })).toHaveCount(0);
		await checkKnownWorld(bob, world, 'authorized');
		await expect(bob.getByRole('heading', { name: 'World scenes' })).toBeFocused();
		await expect(bob.getByText('Member access confirmed.', { exact: true })).toBeVisible();
		await expect(bob.getByText(title, { exact: true })).toHaveCount(0);
		const staleTab = await bobContext.newPage();

		await staleTab.goto(play);
		await expect(staleTab.getByRole('button', { name: 'Cancel request' })).toBeVisible();
		memberPlayStage(info, 'Approve the exact scene and reject a stale choice');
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

		memberPlayStage(info, 'Read through protected storage and refuse a different session');

		const released = bob.waitForResponse((response) => response.url() === `${app}${read}`, {
			timeout: interactionTimeout
		});

		await bob.getByRole('button', { name: 'View scene', exact: true }).press('Enter');
		const readable = await released;

		expect(readable.status()).toBe(200);
		expect(readable.headers()['cache-control']).toBe('private, no-store');

		const foreign = await alice.request.post(`${app}${read}`, {
			headers: {
				origin: app,
				'sec-fetch-site': 'same-origin',
				'X-Motet-Account': aliceAccount.did
			},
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

		// A second Scene prevents an unnamed single choice, not World entry.
		memberPlayStage(info, 'Open the second scene');
		await alice.goto(play);
		await selectListedWorld(alice, aliceAccount, world, 'owner');
		await alice.getByRole('button', { name: 'Check access to open scenes' }).click();
		const secondTitle = `A second scene ${uniqueLabel('s')}`;
		const label = `Thursday ${uniqueLabel('l')}`;
		await reviewScene(alice, secondTitle, bobAccount.did, label);
		await alice.getByRole('button', { name: 'Open scene', exact: true }).click();
		await expect(alice.getByRole('link', { name: 'Continue to scene' })).toBeVisible({
			timeout: interactionTimeout
		});
		await alice.getByRole('link', { name: 'Continue to scene' }).click();
		await expect(alice.getByRole('button', { name: 'View scene', exact: true })).toBeVisible();

		memberPlayStage(info, 'Cancel the old choice and reapprove roster access');
		await bob.getByRole('button', { name: 'Back to scenes' }).click();
		await bob.getByRole('button', { name: 'Cancel request' }).click();
		await checkKnownWorld(bob, world, 'consent-required');
		await bob.getByRole('button', { name: 'Allow member access check' }).click();
		await consent(bob, bobAccount, true, '/play/continue');
		memberPlayStage(info, 'Check the World again with more than one scene');
		await checkKnownWorld(bob, world, 'authorized');
		await expect(bob.getByText('Member access confirmed.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		const choices = bob.getByRole('region', { name: 'Shared scenes' });
		await expect(choices.getByRole('button')).toHaveCount(1);
		await expect(bob.getByText(secondTitle, { exact: true })).toHaveCount(0);
		await expect(bob.getByRole('button', { name: 'View scene', exact: true })).toHaveCount(0);
		await choices.getByRole('button', { name: label, exact: true }).click();
		await approveSceneRead(bob, bobAccount);
		await bob.getByRole('button', { name: 'View scene', exact: true }).click();
		await expect(bob.getByRole('heading', { name: secondTitle, exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await bob.getByRole('button', { name: 'Back to scenes' }).click();
		await bob.getByRole('button', { name: 'Cancel request' }).click();
		await expect(bob.getByLabel('World DID', { exact: true })).toBeVisible();

		const saved = await bob.evaluate(() => ({
			local: Object.entries(localStorage),
			tab: Object.entries(sessionStorage)
		}));

		for (const secret of [world, title, secondTitle, label]) {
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
		await bob.getByRole('link', { name: 'Back to Home' }).click();
		await expect(bob.getByRole('heading', { name: 'Home', level: 1 })).toBeAttached();
		await expect(bob.getByRole('heading', { name: 'Recent Worlds' })).toHaveCount(0);
		await expect(bob.locator('a').filter({ hasText: title })).toHaveCount(0);
	} finally {
		await bobContext.close();
	}
});
