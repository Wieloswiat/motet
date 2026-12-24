import { expect, test, type Page, type Response } from '@playwright/test';
import type { at_motet_pilot_dicedefs as dice } from '@motet/lexicons';
import { attachRoll, expectWorldRoll } from './roll-support.js';
import { app, interactionTimeout, signUp, uniqueLabel, type Account } from './journey-support.js';
import { consent } from './members-world-support.js';
import {
	approveSceneRead,
	checkKnownWorld,
	createMembersWorld,
	reviewScene,
	joinByInvitation,
	assertMemberPlayAvailable,
	memberPlayStage,
	observeMemberPlay
} from './member-play-support.js';

const enabled = process.env.MOTET_E2E_MEMBERS_POST === 'enabled';
const play = `${app}/play/continue`;
const postMethod = '/xrpc/at.motet.pilot.submitMembersPost';
const readMethod = '/xrpc/at.motet.pilot.readMemberScene';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

async function findSceneThroughRoster(page: Page, account: Account, world: string): Promise<void> {
	await page.goto('/');
	await page.getByRole('link', { name: 'Your Worlds and invitations' }).click();
	await checkKnownWorld(page, world, 'consent-required', account);
	await page.getByRole('button', { name: 'Allow member access check' }).click();
	await consent(page, account, true, '/play/continue');
	await checkKnownWorld(page, world, 'authorized', account);
}

async function viewScene(page: Page, title: string): Promise<Response> {
	const [read] = await Promise.all([
		page.waitForResponse((response) => response.url() === `${app}${readMethod}`, {
			timeout: interactionTimeout
		}),
		page.getByRole('button', { name: 'View scene', exact: true }).click()
	]);

	expect(read.status(), 'the reader must receive the authorized scene page').toBe(200);
	expect(read.headers()['cache-control']).toBe('private, no-store');
	await expect(page.getByRole('heading', { name: title, exact: true })).toBeVisible({
		timeout: interactionTimeout
	});

	return read;
}

function waitForPost(page: Page, action: 'send' | 'status'): Promise<Response> {
	return page.waitForResponse(
		(response) => {
			const request = response.request();

			return (
				response.url() === `${app}${postMethod}` &&
				request.method() === 'POST' &&
				request.postDataJSON().action === action
			);
		},
		{ timeout: interactionTimeout }
	);
}

// A PDS send, reload, or grant callback must not create a visible post by itself.
// Compare the exact tenor receipt to the independent member's released archive place.
test('a cast member explicitly posts and a different member reads the exact admitted place', async ({
	page: alice,
	browser
}, info) => {
	test.skip(!enabled, 'Needs the real controlled runtime with the author procedure mounted.');
	test.setTimeout(360_000);

	memberPlayStage(info, 'Sign in owner and verify the controlled AppView');
	observeMemberPlay(alice, info);
	const aliceAccount = await signUp(alice);

	await assertMemberPlayAvailable(alice, info, true);
	memberPlayStage(info, 'Create a World with approved member access');
	const world = await createMembersWorld(alice, aliceAccount);

	const bobContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	try {
		const bob = await bobContext.newPage();
		memberPlayStage(info, 'Sign in a separate member and verify the controlled AppView');
		observeMemberPlay(bob, info);

		const bobAccount = await signUp(bob);
		await assertMemberPlayAvailable(bob, info, true);
		const title = `A scene for author approval ${uniqueLabel('s')}`;
		const text = `A private post ${uniqueLabel('p')}`;
		const actions: string[] = [];
		const navigation: string[] = [];

		bob.on('request', (request) => {
			navigation.push(request.url());

			if (request.url() === `${app}${postMethod}`) actions.push(request.postDataJSON().action);
		});

		memberPlayStage(info, 'Invite a player and accept with their own account');
		await joinByInvitation(alice, bob, world, bobAccount);
		await reviewScene(alice, title, bobAccount.did);
		await alice.getByRole('button', { name: 'Open scene', exact: true }).click();
		await alice
			.getByRole('link', { name: 'Continue to scene' })
			.click({ timeout: interactionTimeout });
		await approveSceneRead(alice, aliceAccount);
		await viewScene(alice, title);
		const alicePosts = alice.getByRole('region', { name: 'Admitted posts' });

		await expect(alicePosts.getByRole('article')).toHaveCount(0);
		memberPlayStage(info, 'Discover the scene through the World list and approve reading');
		await findSceneThroughRoster(bob, bobAccount, world);
		await approveSceneRead(bob, bobAccount);
		await viewScene(bob, title);
		await expect(bob.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
		memberPlayStage(info, 'Approve posting without sending or restoring draft text');
		await bob.getByRole('button', { name: 'Enable posting' }).click();
		await bob.getByRole('button', { name: 'Allow reading and posting' }).click();
		await consent(bob, bobAccount, true, '/play/continue', false);
		await expect(bob.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
		await viewScene(bob, title);
		const editor = bob.getByRole('textbox', { name: 'Write a post' });

		await editor.fill('A draft that must disappear on reload');
		await editor.press('End');

		const leave = bob.waitForEvent('dialog').then(async (dialog) => {
			await dialog.accept();

			return dialog.type();
		});

		await bob.reload();
		expect(await leave).toBe('beforeunload');
		await viewScene(bob, title);
		await expect(editor).toHaveValue('');
		expect(actions).toEqual([]);
		await bob.getByLabel('Posting as').selectOption('out-of-character');
		await editor.fill(text);
		const request = { count: 3, sides: 8, modifier: -2 };
		await attachRoll(bob, request);
		memberPlayStage(info, 'Send once and require a durable admission receipt');
		const submitted = waitForPost(bob, 'send');

		await editor.press('Control+Enter');
		const response = await submitted;

		expect(response.status()).toBe(200);
		expect(response.headers()['cache-control']).toBe('private, no-store');

		const receipt: { status: string; epoch: number; seq: number; published?: boolean } =
			await response.json();

		const attempt: string = response.request().postDataJSON().attempt;
		expect(response.request().postDataJSON().roll).toEqual(request);

		expect(receipt.status).toBe('admitted');
		expect(receipt.published, 'World admission must be durably published before reading').toBe(
			true
		);
		await expect(bob.getByRole('region', { name: 'Write a post' }).getByRole('status')).toHaveText(
			'Admitted and published.'
		);
		await expect(
			bob.getByRole('region', { name: 'Admitted posts' }).getByText(text, { exact: true })
		).toHaveCount(0);
		expect(actions).toEqual(['send']);

		memberPlayStage(info, 'Read the exact admitted place with the separate account');
		await alice.getByRole('button', { name: 'Back to scenes' }).click();

		const readable = await viewScene(alice, title);

		const page: {
			places: {
				kind: string;
				place: { epoch: number; seq: number };
				body?: string;
				register?: string;
				author?: string;
				createdAt?: string;
				roll?: dice.Result;
			}[];
		} = await readable.json();

		const createdAt = page.places[0]?.createdAt ?? '';
		expect(Number.isFinite(Date.parse(createdAt))).toBe(true);
		expect(page.places).toEqual([
			{
				kind: 'post',
				place: { epoch: receipt.epoch, seq: receipt.seq },
				body: text,
				register: 'out-of-character',
				author: bobAccount.did,
				createdAt,
				roll: page.places[0].roll
			}
		]);
		const article = alicePosts.getByRole('article');
		await expect(article).toHaveCount(1);
		await expect(article.getByText(text, { exact: true })).toBeVisible();
		await expectWorldRoll(article, request, page.places[0].roll);
		await expect(article.getByText('3d8-2', { exact: true })).toBeVisible();
		await expect(article.locator('time')).toBeVisible();
		await expect(article.locator('time')).toHaveAttribute('datetime', createdAt);
		await article.locator('summary').click();
		await expect(article.getByText(bobAccount.did, { exact: true })).toBeVisible();

		memberPlayStage(info, 'Reload and check the same attempt explicitly');
		await bob.reload();
		await expect(bob).toHaveURL(play);
		await expect(editor).toHaveCount(0);
		await expect(bob.getByRole('button', { name: 'Check post status' })).toBeVisible();
		expect(actions).toEqual(['send']);
		const status = waitForPost(bob, 'status');

		await bob.getByRole('button', { name: 'Check post status' }).click();
		const checked = await status;

		expect(checked.request().postDataJSON()).toEqual({ action: 'status', attempt });
		expect(await checked.json()).toEqual(receipt);
		expect(actions).toEqual(['send', 'status']);
		await expect(
			bob.getByRole('region', { name: 'Your last post' }).getByRole('status')
		).toHaveText('Admitted and published.');
		await expect(bob.getByText(text, { exact: true })).toHaveCount(0);

		const saved = await bob.evaluate(() => ({
			local: Object.entries(localStorage),
			tab: Object.entries(sessionStorage)
		}));

		expect(saved.tab.filter(([key]) => key.startsWith('motet.members'))).toEqual([
			[`motet.membersPostAttempt.v2:${bobAccount.did}`, attempt]
		]);

		for (const value of [text, title, world]) {
			expect(JSON.stringify(saved).includes(value)).toBe(false);
			expect(
				navigation.some((url) => url.includes(value) || url.includes(encodeURIComponent(value)))
			).toBe(false);
		}

		expect(
			navigation.some((url) =>
				/\/w\/|\/xrpc\/at\.motet\.pilot\.(getWorld|listScenes|getScene|createPost)$/.test(
					new URL(url).pathname
				)
			)
		).toBe(false);
	} finally {
		await bobContext.close();
	}
});
