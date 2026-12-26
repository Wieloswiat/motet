import { expect, test, type APIRequestContext, type Page, type Response } from '@playwright/test';
import {
	type at_motet_pilot_dicedefs as dice,
	at_motet_pilot_membercharacters as characters,
	type at_motet_pilot_readmemberscene as scenes
} from '@motet/lexicons';
import { attachRoll, expectWorldRoll } from './roll-support.js';
import {
	app,
	interactionTimeout,
	pds,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';
import { consent } from './members-world-support.js';
import {
	approveSceneRead,
	checkKnownWorld,
	createMembersWorld,
	joinByInvitation,
	assertMemberPlayAvailable,
	memberPlayStage,
	observeMemberPlay,
	selectListedWorld
} from './member-play-support.js';

const enabled = process.env.MOTET_E2E_MEMBERS_POST === 'enabled';
const play = `${app}/play/continue`;
const postMethod = '/xrpc/at.motet.pilot.submitMembersPost';
const readMethod = '/xrpc/at.motet.pilot.readMemberScene';
const characterMethod = `/xrpc/${characters.MemberCharactersNsid}`;

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

async function requireOath(owner: Page, account: Account, world: string, label: string) {
	await owner.goto(play);
	await selectListedWorld(owner, account, world, 'owner');
	await owner.getByRole('button', { name: 'Manage World', exact: true }).click();
	await owner.getByRole('button', { name: 'Character sheet' }).click();
	await owner.getByRole('radio', { name: /^Custom/ }).check();
	await owner.getByRole('button', { name: 'Add a field' }).click();
	await owner.getByRole('textbox', { name: 'Field label' }).fill(label);
	await owner.getByRole('button', { name: 'Long text', exact: true }).click();
	await owner.getByRole('switch', { name: 'Required' }).click();
	await owner.getByRole('button', { name: 'Save changes' }).click();
	await expect(owner.getByText('World saved.', { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
	await owner.getByRole('button', { name: 'Back to World', exact: true }).click();
}

// A server could publish a public card or cast record even if neither browser ever
// visits a public page. Read both disposable repos independently, without a session.
async function expectNotPublic(
	reader: APIRequestContext,
	world: string,
	author: string,
	secrets: string[]
) {
	for (const [origin, did] of [
		[pds, author],
		['https://tenor.motet.test', world]
	]) {
		const repo = await reader.get(`${origin}/xrpc/com.atproto.sync.getRepo`, { params: { did } });
		expect(repo.status(), 'public repo must be readable').toBe(200);
		const body = await repo.body();
		expect(body.includes(did), 'public commit must identify the repository').toBe(true);
		expect(
			secrets.some((value) => body.includes(value)),
			`private text at ${origin}`
		).toBe(false);
	}
}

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
	browser,
	request: reader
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
		memberPlayStage(info, 'Set a required field in the members-only World');
		const field = `First oath ${uniqueLabel('o')}`;
		const oath = `Guard the gate ${uniqueLabel('g')}`;
		await requireOath(alice, aliceAccount, world, field);

		memberPlayStage(info, 'Create a private character and open a scene with that player');
		const name = `Warden ${uniqueLabel('c')}`;
		const revised = `Scout ${uniqueLabel('c')}`;
		const summary = `A private story ${uniqueLabel('c')}`;
		await bob.getByRole('button', { name: 'Characters' }).click();
		await bob.getByRole('button', { name: 'New character' }).click();
		const characterName = bob.getByRole('textbox', { name: 'Name', exact: true });
		const save = bob.getByRole('button', { name: 'Save character' });
		await characterName.fill(name);
		await bob.getByLabel('Summary (optional)').fill(summary);
		// The member must get the owner's template, not an optional or classic fallback.
		const oathField = bob.getByRole('textbox', { name: field, exact: true });
		await save.click();
		await expect(oathField).toBeFocused();
		await expect(characterName).toHaveValue(name);
		await oathField.fill(oath);

		const [created] = await Promise.all([
			bob.waitForResponse(
				(response) =>
					response.url() === `${app}${characterMethod}` &&
					response.request().postDataJSON().action === 'create',
				{ timeout: interactionTimeout }
			),
			save.click()
		]);

		expect(created.status()).toBe(200);
		expect(created.headers()['cache-control']).toBe('private, no-store');
		const result: characters.MemberCharactersOutput = await created.json();
		const { id, author } = result.entries[0];
		expect(author === bobAccount.did && !result.owner).toBe(true);
		await expect(bob.getByText(summary, { exact: true })).toBeVisible();
		expect(
			await bob.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)
		).toBe(true);

		const privateSheet = [field, oath, id, summary, name];
		await expectNotPublic(reader, world, author, privateSheet);

		const anonymous = await reader.post(characterMethod, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': author },
			data: { action: 'get', world, id, actor: author }
		});

		expect(anonymous.status(), 'the sheet requires a session, not just the author DID').toBe(401);

		await alice.getByRole('button', { name: 'Characters', exact: true }).click();
		await alice.getByRole('button', { name: /^Warden / }).click();
		await expect(alice.getByText(oath, { exact: true })).toBeVisible();
		await expect(alice.getByRole('button', { name: 'Edit character' })).toHaveCount(0);
		await alice.getByRole('button', { name: 'Back to characters' }).click();
		await alice.getByRole('button', { name: 'Back to World', exact: true }).click();
		await alice.getByRole('button', { name: 'Check access to open scenes' }).click();
		await alice.getByRole('button', { name: 'Open a scene', exact: true }).click();
		await alice.getByLabel('Scene title').fill(title);
		await alice.getByRole('button', { name: 'Choose characters' }).click();
		const choose = alice.getByRole('button', { name: /^Warden / });
		await choose.click();

		// The owner cannot tell from the unchanged name that the player revised the sheet.
		memberPlayStage(info, 'Reopen the private sheet and change the selected revision');
		await bob.getByRole('button', { name: 'Back to characters' }).click();
		await bob.getByRole('button', { name: 'Yours', exact: true }).click();
		await bob.getByRole('searchbox', { name: 'Find a character on this page' }).fill(name);
		await bob.getByRole('button', { name: /^Warden / }).click();
		await expect(bob.getByText(summary, { exact: true })).toBeVisible();
		await bob.getByRole('button', { name: 'Edit character' }).click();
		await expect(oathField).toHaveValue(oath);
		const update = `${summary} continued`;
		await bob.getByLabel('Summary (optional)').fill(update);
		await save.click();
		await expect(bob.getByText(update, { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		const review = alice.getByRole('button', { name: 'Review scene' });
		await review.click();
		await expect(alice.getByText(/A character changed/)).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(alice.getByLabel('Scene title')).toHaveValue(title);
		await expect(alice.getByRole('button', { name: 'Open scene', exact: true })).toHaveCount(0);
		await alice.getByRole('button', { name: 'Choose characters' }).click();
		await expect(choose).toContainText('Use updated character');
		await choose.click();
		await review.click();
		await expect(alice.getByRole('heading', { name: 'Review your scene' })).toBeFocused({
			timeout: interactionTimeout
		});
		await alice.getByRole('button', { name: 'Open scene', exact: true }).click();
		await alice
			.getByRole('link', { name: 'Continue to scene' })
			.click({ timeout: interactionTimeout });
		await approveSceneRead(alice, aliceAccount);
		const firstRead = await viewScene(alice, title);
		const scene: scenes.ReadMemberSceneOutput = await firstRead.json();
		const role = scene.memberRoles?.[0];
		expect(scene.memberRoles?.length).toBe(1);
		expect(role?.id === id && role.author === author && role.name === name).toBe(true);
		const alicePosts = alice.getByRole('region', { name: 'Admitted posts' });

		await expect(alicePosts.getByRole('article')).toHaveCount(0);
		// Reading and speaking as a scene character must not depend on the live directory.
		memberPlayStage(info, 'Rename and remove the character after casting');
		await bob.getByRole('button', { name: 'Edit character' }).click();
		await characterName.fill(revised);
		await save.click();
		await expect(bob.getByRole('heading', { name: revised })).toBeVisible({
			timeout: interactionTimeout
		});
		await bob.getByRole('button', { name: 'Remove character' }).click();
		await bob.getByRole('button', { name: 'Confirm removal' }).click();
		await expect(bob.getByText('No characters here yet.')).toBeVisible({
			timeout: interactionTimeout
		});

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
		expect(response.request().postDataJSON()).not.toHaveProperty('memberCharacter');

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

		memberPlayStage(info, 'Post in character and verify the original byline');
		await bob.getByRole('button', { name: 'Dismiss post result' }).click();
		await viewScene(bob, title);
		await expect(
			bob.getByRole('region', { name: 'Write a post' }).getByText(name, { exact: true })
		).toBeVisible();
		const story = `In the forest ${uniqueLabel('s')}`;
		await editor.fill(story);
		const posting = waitForPost(bob, 'send');
		await editor.press('Control+Enter');
		const posted = await posting;
		expect(posted.request().postDataJSON().memberCharacter === id).toBe(true);
		expect((await posted.json()).published).toBe(true);
		await alice.getByRole('button', { name: 'Back to scenes' }).click();
		await viewScene(alice, title);
		await expect(article).toHaveCount(2);
		await expect(article.first().getByText(name, { exact: true })).toHaveCount(0);
		await expect(article.last().getByText(story, { exact: true })).toBeVisible();
		await expect(article.last().getByText(name, { exact: true })).toBeVisible();

		const current = await bob.evaluate(() =>
			JSON.stringify([localStorage, sessionStorage, history.state])
		);

		const privatePlay = [...privateSheet, text, title, revised, story];
		await expectNotPublic(reader, world, author, privatePlay);

		for (const value of [world, ...privatePlay]) {
			expect(JSON.stringify(saved).includes(value)).toBe(false);
			expect(current.includes(value)).toBe(false);
			expect(
				navigation.some((url) => url.includes(value) || url.includes(encodeURIComponent(value)))
			).toBe(false);
		}

		expect(
			navigation.some((url) =>
				/\/w\/|\/xrpc\/at\.motet\.pilot\.(getWorld|listScenes|getScene|createPost|getPublicCharacter|listCharacters|listWorldCharacters|createCharacter)$/.test(
					new URL(url).pathname
				)
			)
		).toBe(false);
	} finally {
		await bobContext.close();
	}
});
