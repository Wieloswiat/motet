import { randomUUID } from 'node:crypto';
import type {
	at_motet_pilot_memberlore as loreApi,
	at_motet_pilot_memberoverview as overviewApi,
	at_motet_pilot_memberscenedirectory as scenes
} from '@motet/lexicons';
import { expect, test, type APIRequestContext, type Locator, type Page } from '@playwright/test';
import { app, interactionTimeout, signUp, uniqueLabel, type Account } from './journey-support.js';
import { consent } from './members-world-support.js';
import {
	approveSceneRead,
	selectListedWorld,
	checkKnownWorld,
	createMembersWorld,
	expectNotPublic,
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
const resume = '/xrpc/at.motet.pilot.resumeMemberRoster';
const directory = '/xrpc/at.motet.pilot.memberSceneDirectory';
const lore = '/xrpc/at.motet.pilot.memberLore';
const overview = '/xrpc/at.motet.pilot.memberOverview';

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

async function privateAction(control: Locator, method: string, actor: string, expected = 200) {
	const [reply] = await Promise.all([
		control.page().waitForResponse(`${app}${method}`, { timeout: interactionTimeout }),
		control.click()
	]);

	expect(reply.status(), method).toBe(expected);
	expect(reply.headers()['cache-control']).toBe('private, no-store');
	const request = reply.request();
	expect(request.method()).toBe('POST');
	expect((await request.headerValue('X-Motet-Account')) === actor).toBe(true);

	return reply;
}

// A callback must not read the roster itself or resume the wrong pending approval.
async function continueToScenes(
	page: Page,
	account: Account,
	world: string,
	requests: ReturnType<typeof watch>
) {
	const counts = () => [resume, bridge, directory, read].map(requests.count);
	const before = counts();
	await page.getByRole('button', { name: 'Allow member access check' }).click();
	await consent(page, account, true, '/play/continue');
	const next = page.getByRole('button', { name: 'Continue to scenes', exact: true });
	await expect(next).toBeVisible();
	await expect(page.getByRole('button', { name: 'View scene', exact: true })).toHaveCount(0);
	expect(counts()).toEqual(before);

	const landing = requests.urls.findLast(
		(url) =>
			url.origin === app &&
			url.pathname === '/play/continue' &&
			url.searchParams.has('consentAttempt')
	);

	const attempt = landing?.searchParams.get('consentAttempt');
	expect(!!attempt).toBe(true);

	const [roster, reply] = await Promise.all([
		page.waitForResponse(`${app}${bridge}`, { timeout: interactionTimeout }),
		privateAction(next, resume, account.did)
	]);

	expect(roster.status()).toBe(200);
	expect(roster.headers()['cache-control']).toBe('private, no-store');
	const input: { actor: string; attempt: string } = reply.request().postDataJSON();
	expect(input.actor === account.did && input.attempt === attempt).toBe(true);
	expect((await reply.json()).world === world).toBe(true);

	await expect(page.getByRole('heading', { name: 'World scenes' })).toBeFocused();
	await expect(page.getByText('Member access confirmed.', { exact: true })).toBeVisible();
	await expect(page).toHaveURL(play);
}

async function expectPrivate(page: Page, urls: URL[], secrets: string[]) {
	const saved = await page.evaluate(() =>
		JSON.stringify([
			localStorage,
			sessionStorage,
			history.state,
			location.href,
			document.referrer,
			...Array.from(document.links, (link) => link.href)
		])
	);

	for (const secret of secrets) {
		const encoded = encodeURIComponent(secret);
		expect(saved.includes(secret) || saved.includes(encoded)).toBe(false);
		expect(
			urls.some(
				(url) => url.href.includes(secret) || url.href.replaceAll('+', '%20').includes(encoded)
			)
		).toBe(false);
	}

	expect(
		urls.some((url) =>
			/\/w\/|\/xrpc\/at\.motet\.pilot\.(getWorld|listScenes|getScene|createPost|getLore|editLore)$/.test(
				url.pathname
			)
		)
	).toBe(false);
}

// Hiding the editor is not enough: an ordinary member cannot save a page, even
// with the page ID and revision they just read. An anonymous reader gets neither.
async function checkLore(
	owner: Page,
	host: Account,
	member: Page,
	actor: string,
	reader: APIRequestContext,
	world: string
) {
	const title = `The North Gate ${uniqueLabel('l')}`;
	const text = `A crow keeps the key ${uniqueLabel('g')}`;
	await owner.goto(play);
	await selectListedWorld(owner, host, world, 'owner');
	await owner.getByRole('button', { name: 'Lore', exact: true }).click();
	await owner.getByRole('button', { name: 'New page' }).click();
	await owner.getByRole('textbox', { name: 'Title', exact: true }).fill(title);
	await owner.getByRole('textbox', { name: 'Page text' }).fill(text);
	await privateAction(owner.getByRole('button', { name: 'Save page' }), lore, host.did);
	await expect(owner.getByRole('article').getByText(text, { exact: true })).toBeVisible();
	await expect(owner).toHaveURL(play);

	await privateAction(member.getByRole('button', { name: 'Lore', exact: true }), lore, actor);
	const item = member.getByRole('tree').getByRole('button', { name: title, exact: true });
	await expect(item).toBeVisible();
	await expect(member.getByText(text, { exact: true })).toHaveCount(0);
	const reply = await privateAction(item, lore, actor);
	const book: loreApi.MemberLoreOutput = await reply.json();
	expect(book.actor === actor && book.world === world && !book.canEdit).toBe(true);

	if (!book.current) throw new Error('Expected the selected Lore page');
	const { page, revision } = book.current;
	await expect(member.getByRole('article').getByText(text, { exact: true })).toBeVisible();
	await expect(member.getByRole('button', { name: /^(New|Edit|Delete) page$/ })).toHaveCount(0);
	await expect(member).toHaveURL(play);
	expect(
		await member.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)
	).toBe(true);

	const headers = { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': actor };
	const data: loreApi.MemberLoreInput = reply.request().postDataJSON();
	const anonymous = await reader.post(lore, { headers, data });
	expect(anonymous.status()).toBe(401);
	expect((await anonymous.body()).includes(text)).toBe(false);

	const denied = await member.request.post(lore, {
		headers,
		data: {
			actor,
			world,
			action: 'save',
			page,
			revision,
			op: randomUUID(),
			content: { title, body: 'Changed', info: [], links: [] }
		}
	});

	expect(denied.status()).toBe(403);
	expect((await denied.json()).error).toBe('Forbidden');

	return { secrets: [title, text, page], headers, data };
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
		observed.urls.some((url) =>
			[bridge, status, open, read, list, resume, directory, lore, overview].includes(url.pathname)
		)
	).toBe(false);
});

// The actual opener and the roster member each need their own exact Scene access.
// A reload or provider callback must not create anything or load the chosen Scene on its own.
test('an owner opens a scene and a different member can find and explicitly read it', async ({
	page: alice,
	browser,
	request: reader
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

		memberPlayStage(info, 'Create private Lore and read it as an ordinary member');
		const book = await checkLore(alice, aliceAccount, bob, bobAccount.did, reader, world);
		await expectPrivate(alice, aliceRequests.urls, [world, ...book.secrets]);
		await expectPrivate(bob, bobRequests.urls, [world, ...book.secrets]);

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
		expect(bobRequests.count(resume)).toBe(0);
		await expect(bob.getByRole('button', { name: 'Continue to scenes' })).toHaveCount(0);

		await checkKnownWorld(bob, world, 'consent-required');
		await continueToScenes(bob, bobAccount, world, bobRequests);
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

		const prose = [title, secondTitle, label, ...book.secrets];
		await expectPrivate(bob, bobRequests.urls, [world, ...prose]);
		await bob.getByRole('link', { name: 'Back to Home' }).click();
		await expect(bob.getByRole('heading', { name: 'Home', level: 1 })).toBeAttached();
		await expect(bob.getByRole('heading', { name: 'Recent Worlds' })).toHaveCount(0);
		await expect(bob.locator('a').filter({ hasText: title })).toHaveCount(0);

		memberPlayStage(info, 'Choose the World on Home without opening any scene');
		const membership = await bobContext.newPage();
		const home = watch(membership);
		observeMemberPlay(membership, info);
		await membership.goto('/');
		await membership.getByRole('button', { name: 'Show memberships and invitations' }).click();
		const card = membership.getByRole('link', { name: /Members only · Member/ });
		await expect(card).toHaveAttribute('href', '/play/continue');
		const details = await privateAction(card, overview, bobAccount.did);
		const table: overviewApi.MemberOverviewOutput = await details.json();
		expect(table.world === world && table.actor === bobAccount.did && !table.owner).toBe(true);
		await expect(membership).toHaveURL(play);
		const leave = membership.getByRole('button', { name: 'Leave World', exact: true });
		await expect(leave).toBeVisible({ timeout: interactionTimeout });
		expect(home.count(bridge)).toBe(0);
		expect(home.count(read)).toBe(0);
		expect(home.count(lore)).toBe(0);
		await expectPrivate(membership, home.urls, [world, table.details.displayName, ...prose]);

		// Sharing one label must not strand the original, unlabeled scene. The
		// directory itself cannot disclose either title or grant read access.
		memberPlayStage(info, 'Return to the first scene through the full directory');
		await bob.goto(play);
		await checkKnownWorld(bob, world, 'consent-required');
		await continueToScenes(bob, bobAccount, world, bobRequests);
		const unnamed = bob.getByRole('button', { name: /Unnamed scene · [A-F0-9]{10}/ });
		await expect(unnamed).toHaveCount(0);
		expect(bobRequests.count(directory)).toBe(0);

		const listing = await privateAction(
			bob.getByRole('button', { name: 'Browse all scenes' }),
			directory,
			bobAccount.did
		);

		const entries: scenes.MemberSceneDirectoryOutput = await listing.json();
		const original = entries.choices?.find((entry) => !entry.label);

		if (!original) throw new Error('Unlabeled scene missing from the directory');
		const result = await listing.text();
		expect(result.includes(title) || result.includes(secondTitle)).toBe(false);
		await expect(choices.getByRole('button')).toHaveCount(1);
		await expect(choices.getByRole('button', { name: label, exact: true })).toBeVisible();
		await expect(unnamed).toContainText(original.code);

		const selected = await privateAction(unnamed, directory, bobAccount.did);
		expect(selected.request().postDataJSON().choice === original.choice).toBe(true);
		await approveSceneRead(bob, bobAccount);
		expect(bobRequests.count(read)).toBe(2);
		const view = bob.getByRole('button', { name: 'View scene', exact: true });
		const reopened = await privateAction(view, read, bobAccount.did);
		await expect(bob.getByRole('heading', { name: title, exact: true })).toBeVisible();
		await expect(bob).toHaveURL(play);
		await bob.getByRole('button', { name: 'Back to scenes' }).click();
		await expect(view).toBeVisible();

		// Keep the successful choice live. Cancelling it before leaving would make
		// the next read fail even if the server never rechecked membership.
		memberPlayStage(info, 'Leave in another tab and lose both scene and Lore access');
		await leave.click();

		const left = await privateAction(
			membership.getByRole('button', { name: 'Confirm leaving' }),
			'/xrpc/at.motet.pilot.membership',
			bobAccount.did
		);

		expect((await left.json()).status).toBe('outside');
		await expect(leave).toHaveCount(0);
		await expect(membership.getByRole('button', { name: 'Lore', exact: true })).toHaveCount(0);
		const refused = await privateAction(view, read, bobAccount.did, 404);
		const old: { id: string } = reopened.request().postDataJSON();
		expect(refused.request().postDataJSON().id === old.id).toBe(true);
		expect('title' in (await refused.json())).toBe(false);
		await expect(view).toHaveCount(0);
		await expect(bob.getByText(title, { exact: true })).toHaveCount(0);
		const denied = await bob.request.post(lore, { headers: book.headers, data: book.data });
		expect(denied.status()).toBe(403);
		expect(denied.headers()['cache-control']).toBe('private, no-store');
		expect((await denied.json()).error).toBe('Forbidden');
		const body = await denied.text();
		expect(book.secrets.some((value) => body.includes(value))).toBe(false);

		const secrets = [world, table.details.displayName, ...prose, original.choice, old.id];

		for (const tab of [membership, bob]) {
			const rendered = await tab.locator('main').textContent();
			expect(secrets.some((value) => rendered?.includes(value))).toBe(false);
		}

		await expectPrivate(alice, aliceRequests.urls, secrets);
		await expectPrivate(bob, bobRequests.urls, secrets);
		await expectPrivate(membership, home.urls, secrets);
		await expectNotPublic(reader, world, [aliceAccount.did, bobAccount.did], prose);
	} finally {
		await bobContext.close();
	}
});
