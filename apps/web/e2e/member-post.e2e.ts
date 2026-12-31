import { isDeepStrictEqual } from 'node:util';
import { expect, test, type Page, type Response } from '@playwright/test';
import {
	type at_motet_pilot_dicedefs as dice,
	at_motet_pilot_memberactivity as activity,
	at_motet_pilot_memberaway as away,
	at_motet_pilot_membercharacters as characters,
	at_motet_pilot_memberdraft as drafts,
	at_motet_pilot_memberprogress as progress,
	at_motet_pilot_membersceneedit as edits,
	at_motet_pilot_memberturn as turns,
	type at_motet_pilot_readmemberscene as scenes
} from '@motet/lexicons';
import { attachRoll, expectWorldRoll } from './roll-support.js';
import {
	app,
	interactionTimeout,
	signIn,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';
import { consent } from './members-world-support.js';
import {
	approveSceneRead,
	checkKnownWorld,
	createMembersWorld,
	expectNotPublic,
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
const activityMethod = `/xrpc/${activity.MemberActivityNsid}`;
const editMethod = `/xrpc/${edits.MemberSceneEditNsid}`;
const characterMethod = `/xrpc/${characters.MemberCharactersNsid}`;
const draftMethod = `/xrpc/${drafts.MemberDraftNsid}`;
const turnMethod = `/xrpc/${turns.MemberTurnNsid}`;
const progressMethod = `/xrpc/${progress.MemberProgressNsid}`;
const awayMethod = `/xrpc/${away.MemberAwayNsid}`;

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

async function findSceneThroughRoster(page: Page, account: Account, world: string): Promise<void> {
	await page.goto('/');
	await page.getByRole('link', { name: 'Your Worlds and invitations' }).click();
	await checkKnownWorld(page, world, 'consent-required', account);
	await page.getByRole('button', { name: 'Allow member access check' }).click();
	await consent(page, account, true, '/play/continue');
	await checkKnownWorld(page, world, 'authorized', account);
}

async function waitForScenePage(page: Page) {
	const read = await page.waitForResponse(`${app}${readMethod}`, { timeout: interactionTimeout });
	expect(read.status(), 'the reader must receive the authorized scene page').toBe(200);
	expect(read.headers()['cache-control']).toBe('private, no-store');

	return read;
}

async function viewScene(page: Page, title: string): Promise<Response> {
	const [read] = await Promise.all([
		waitForScenePage(page),
		page.getByRole('button', { name: 'View scene', exact: true }).click()
	]);

	await expect(page.getByRole('heading', { name: title, exact: true })).toBeVisible({
		timeout: interactionTimeout
	});

	return read;
}

async function waitForAction(page: Page, method: string, action: string): Promise<Response> {
	const reply = await page.waitForResponse(
		(response) => {
			const request = response.request();

			return (
				response.url() === `${app}${method}` &&
				request.method() === 'POST' &&
				request.postDataJSON().action === action
			);
		},
		{ timeout: interactionTimeout }
	);

	expect(reply.status(), `${method} ${action}`).toBe(200);
	expect(reply.headers()['cache-control']).toBe('private, no-store');

	return reply;
}

function expectNoSceneRead(urls: string[]) {
	for (const method of [readMethod, turnMethod, progressMethod, draftMethod, editMethod]) {
		expect(urls.includes(`${app}${method}`), `unexpected ${method}`).toBe(false);
	}
}

async function catchUp(page: Page, title: string) {
	const [schedule, position, read] = await Promise.all([
		waitForAction(page, turnMethod, 'status'),
		waitForAction(page, progressMethod, 'status'),
		viewScene(page, title)
	]);

	const turn: turns.MemberTurnOutput = await schedule.json();
	const { id, bookmark }: progress.MemberProgressOutput = await position.json();
	expect(turn.id === id && id === read.request().postDataJSON().id).toBe(true);

	return { read, turn, bookmark };
}

// Listing a turn is not permission to load the page. A callback that auto-opens
// it could expose prose on Home or skip the first unread post on another device.
async function readFromHome(
	page: Page,
	account: Account,
	world: string,
	urls: string[],
	expected: scenes.ReadMemberSceneOutput,
	bookmark: scenes.Place,
	withheld: string[]
) {
	await page.goto('/');
	const shelf = page.getByRole('region', { name: 'Private activity' });
	const check = shelf.getByRole('button', { name: 'Check private activity' });
	await expect(check).toBeVisible();
	expect(urls.includes(`${app}/xrpc/at.motet.pilot.listMemberWorlds`)).toBe(false);
	expect(urls.includes(`${app}${activityMethod}`)).toBe(false);

	const [listed] = await Promise.all([waitForAction(page, activityMethod, 'list'), check.click()]);
	const list: activity.MemberActivityOutput = await listed.json();
	expect(list.actor === account.did && list.world === world).toBe(true);
	const entry = list.entries?.[0];

	if (!entry?.choice || !entry.code) throw new Error('Missing private activity choice');
	expect(entry.label === undefined).toBe(true);
	const row = shelf.getByRole('button', { name: /Unnamed scene/ });
	await expect(row).toContainText('Your turn');
	await expect(row).toContainText('Unread posts');
	expect((await row.innerText()).includes(entry.code)).toBe(true);
	expect(urls.filter((url) => url === `${app}${activityMethod}`).length).toBe(1);
	const home = await browserState(page);

	const [selected] = await Promise.all([
		waitForAction(page, activityMethod, 'select'),
		row.click()
	]);

	const { pending }: activity.MemberActivityOutput = await selected.json();
	expect(selected.request().postDataJSON().choice === entry.choice).toBe(true);

	if (!pending?.id || pending.purpose !== 'read' || pending.status !== 'selected')
		throw new Error('Expected a pending read choice, not a grant');
	await expect(page).toHaveURL(play);
	const allow = page.getByRole('button', { name: 'Allow scene reading' });
	await expect(allow).toBeVisible();
	const approval = await browserState(page);

	for (const reply of [listed, selected]) {
		expect((await reply.request().headerValue('X-Motet-Account')) === account.did).toBe(true);
		const body = await reply.body();
		expect(
			withheld.some((value) => body.includes(value)),
			'private text in activity'
		).toBe(false);
	}

	await allow.click();
	await consent(page, account, true, '/play/continue', false);
	await expect(page.getByRole('button', { name: 'View scene', exact: true })).toBeVisible();
	expectNoSceneRead(urls);
	const result = await catchUp(page, expected.title);
	expect(result.turn.id === pending.id).toBe(true);
	expect(result.bookmark).toEqual(bookmark);
	expect(isDeepStrictEqual(await result.read.json(), expected), 'same admitted page').toBe(true);
	await expect(page.getByRole('button', { name: 'Jump to unread' })).toBeVisible();
	await page.getByRole('button', { name: 'Back to scenes' }).click();
	await page.getByRole('button', { name: 'Cancel request' }).click();
	await expect(page.getByLabel('World DID', { exact: true })).toBeVisible();

	return { secrets: [entry.choice, entry.code, pending.id], home, approval };
}

async function expectByline(page: Page, name: string, story: string) {
	const posts = page.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
	await expect(posts).toHaveCount(2);
	await expect(posts.first().getByText(name, { exact: true })).toHaveCount(0);
	await expect(posts.last().getByText(story, { exact: true })).toBeVisible();
	await expect(posts.last().getByText(name, { exact: true })).toBeVisible();
	await expect(posts.last().locator('strong')).toHaveText(story);
}

// Only the role is removed. Bob can still write as a narrator, but using the
// current assignments to render older posts would lose the admitted speaker.
async function editScene(
	owner: Page,
	action: 'set' | 'close' | 'reopen',
	admitted: scenes.ReadMemberSceneOutput
) {
	const panel = owner.getByRole('region', { name: 'Scene management' });
	const button = (name: string) => panel.getByRole('button', { name, exact: true });
	await button('Manage scene').click();

	if (action === 'set') {
		await panel.getByRole('list', { name: 'Assigned characters' }).getByRole('button').click();
		await button('Review cast').click();
	} else await button(action === 'close' ? 'Close scene' : 'Reopen scene').click();

	const [edit, refresh] = await Promise.all([
		waitForAction(owner, editMethod, action),
		waitForScenePage(owner),
		button(action === 'set' ? 'Save cast' : `Confirm ${action}`).click()
	]);

	const saved: edits.MemberSceneEditOutput = await edit.json();
	expect(saved.op === edit.request().postDataJSON().op).toBe(true);
	expect(saved.id === refresh.request().postDataJSON().id).toBe(true);
	expect(saved.closed).toBe(action === 'close');
	const current: scenes.ReadMemberSceneOutput = await refresh.json();
	expect(!!current.closed).toBe(saved.closed);
	expect(current.memberRoles ?? []).toHaveLength(0);
	expect(isDeepStrictEqual(current.memberHistory, admitted.memberRoles), 'original speaker').toBe(
		true
	);
	expect(isDeepStrictEqual(current.places, admitted.places), 'admissions unchanged').toBe(true);
	await expect(button('Manage scene')).toBeEnabled();

	return saved.sceneCid;
}

async function checkClosedDraft(owner: Page, reply: string) {
	await expect(owner.getByRole('group', { name: 'Protected draft' })).toContainText(
		'This scene is closed.'
	);
	const saved = owner.getByRole('textbox', { name: 'Saved draft text' });
	await expect(saved).toHaveCount(0);
	await loadDraft(owner);
	await expect(saved).toBeVisible();
	await expect(saved).toBeEnabled();
	await expect(saved).not.toBeEditable();
	expect((await saved.inputValue()) === reply).toBe(true);
	await expect(owner.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);

	for (const name of ['Post', 'Quote', 'Save draft', 'Pass this turn'])
		await expect(owner.getByRole('button', { name, exact: true })).toHaveCount(0);
}

async function approvePosting(page: Page, account: Account, title: string) {
	await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
	await page.getByRole('button', { name: 'Enable posting' }).click();
	await page.getByRole('button', { name: 'Allow reading and posting' }).click();
	await consent(page, account, true, '/play/continue', false);
	await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);

	return viewScene(page, title);
}

async function reloadWithoutSaving(page: Page, title: string) {
	const editor = page.getByRole('textbox', { name: 'Write a post' });
	await editor.fill('A draft that must disappear on reload');
	await editor.press('End');

	const leave = page.waitForEvent('dialog').then(async (dialog) => {
		await dialog.accept();

		return dialog.type();
	});

	await page.reload();
	expect(await leave).toBe('beforeunload');
	const read = await viewScene(page, title);
	await expect(editor).toHaveValue('');

	return read;
}

async function saveDraft(page: Page, draft: string, marker: string) {
	await page.getByLabel('Posting as').selectOption('out-of-character');
	await page.getByRole('textbox', { name: 'Write a post' }).fill(draft);

	const [stored] = await Promise.all([
		waitForAction(page, draftMethod, 'save'),
		page.getByRole('button', { name: 'Save draft', exact: true }).click()
	]);

	await expect(page.getByRole('status').filter({ hasText: 'Draft saved.' })).toBeVisible();
	expect((await stored.body()).includes(marker)).toBe(false);
	expect((await browserState(page)).includes(marker)).toBe(false);
}

async function loadDraft(page: Page) {
	const [reply] = await Promise.all([
		waitForAction(page, draftMethod, 'get'),
		page.getByRole('button', { name: 'Load draft', exact: true }).click()
	]);

	return reply;
}

async function restoreProse(page: Page, account: Account, draft: string) {
	const editor = page.getByRole('textbox', { name: 'Write a post' });
	await expect(editor).toHaveValue('');
	const reply = await loadDraft(page);
	expect((await reply.request().headerValue('X-Motet-Account')) === account.did).toBe(true);
	await expect(page.getByRole('status').filter({ hasText: 'Draft loaded.' })).toBeVisible();
	await expect(editor).toHaveValue(draft);
	await expect(page.getByLabel('Posting as')).toHaveValue('in-character');
	await expect(page.getByRole('button', { name: 'Add roll' })).toBeVisible();
}

async function expectNoDraft(page: Page) {
	const reply = await loadDraft(page);
	expect(Object.keys(await reply.json())).toEqual(['id']);
	await expect(page.getByRole('status').filter({ hasText: 'No saved draft.' })).toBeVisible();
	await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveValue('');
}

function browserState(page: Page) {
	return page.evaluate(() =>
		JSON.stringify([localStorage, sessionStorage, history.state, location.href, document.referrer])
	);
}

// A turn check can skip an absent player, but must not share the note with the cast.
async function goAway(owner: Page, player: Page, playerDid: string) {
	const note = `Camping until the weekend ${uniqueLabel('n')}`;
	await owner.getByRole('button', { name: 'Away', exact: true }).click();
	await owner.getByRole('switch', { name: 'Away', exact: true }).click();
	await owner.getByLabel('Note to the table').fill(note);
	await Promise.all([
		waitForAction(owner, awayMethod, 'set'),
		owner.getByRole('button', { name: 'Share Away status' }).click()
	]);
	await expect(owner.getByText('You’re away. Your turns are skipped.')).toBeVisible();

	const [refreshed] = await Promise.all([
		waitForAction(player, turnMethod, 'status'),
		player.getByRole('button', { name: 'Refresh turn' }).click()
	]);

	const turn: turns.MemberTurnOutput = await refreshed.json();
	expect(turn.current === playerDid).toBe(true);
	expect((await refreshed.body()).includes(note)).toBe(false);
	await expect(player.getByRole('button', { name: 'Pass this turn' })).toBeVisible();

	const [own] = await Promise.all([
		waitForAction(player, awayMethod, 'status'),
		player.getByRole('button', { name: 'Away', exact: true }).click()
	]);

	expect((await own.body()).includes(note)).toBe(false);
	const show = player.getByRole('button', { name: 'Show away players' });
	await expect(show).toBeVisible();
	await expect(player.getByText(note)).toHaveCount(0);
	await Promise.all([waitForAction(player, awayMethod, 'list'), show.click()]);
	await expect(
		player.getByRole('region', { name: 'Away players' }).getByText(note, { exact: true })
	).toBeVisible();

	return note;
}

// A PDS send, reload, or grant callback must not create a visible post by itself.
// Compare the exact tenor receipt to the independent member's released archive place.
// A reader that marked on load could skip new prose. Advancing on every admission
// would give the turn back before the current player even speaks in character.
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
		const draftActions: string[] = [];
		const navigation: string[] = [];

		bob.on('request', (request) => {
			navigation.push(request.url());

			if (request.url() === `${app}${postMethod}`) actions.push(request.postDataJSON().action);

			if (request.url() === `${app}${draftMethod}`)
				draftActions.push(request.postDataJSON().action);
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
			waitForAction(bob, characterMethod, 'create'),
			save.click()
		]);

		const result: characters.MemberCharactersOutput = await created.json();
		const { id, author } = result.entries[0];
		expect(author === bobAccount.did && !result.owner).toBe(true);
		await expect(bob.getByText(summary, { exact: true })).toBeVisible();
		expect(
			await bob.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)
		).toBe(true);

		const privateSheet = [field, oath, id, summary, name];
		await expectNotPublic(reader, world, [author], privateSheet);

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
		await alice.getByRole('radio', { name: 'In order' }).check();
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
		let marks = 0;

		function watchOwner(page: Page) {
			const urls: string[] = [];
			page.on('request', (request) => {
				urls.push(request.url());

				if (request.url() === `${app}${progressMethod}` && request.postDataJSON().action === 'mark')
					marks++;
			});

			return urls;
		}

		const ownerNavigation = watchOwner(alice);
		await approveSceneRead(alice, aliceAccount);
		await expect(alice.getByRole('button', { name: 'View scene' })).toBeVisible();
		expectNoSceneRead(ownerNavigation);
		const firstRead = await viewScene(alice, title);
		const scene: scenes.ReadMemberSceneOutput = await firstRead.json();
		const role = scene.memberRoles?.[0];
		expect(scene.memberRoles?.length).toBe(1);
		expect(role?.id === id && role.author === author && role.name === name).toBe(true);
		const alicePosts = alice.getByRole('region', { name: 'Admitted posts' });

		await expect(alicePosts.getByRole('article')).toHaveCount(0);
		memberPlayStage(info, 'Pass the opening turn to the other player');

		const [passed] = await Promise.all([
			waitForAction(alice, turnMethod, 'pass'),
			alice.getByRole('button', { name: 'Pass this turn' }).click()
		]);

		const handoff: turns.MemberTurnOutput = await passed.json();
		expect(handoff.current === bobAccount.did).toBe(true);
		await expect(alice.getByRole('status').filter({ hasText: 'Up next' })).toBeVisible();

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
		expectNoSceneRead(navigation);
		await viewScene(bob, title);
		memberPlayStage(info, 'Approve posting without sending or restoring draft text');
		await approvePosting(bob, bobAccount, title);
		const editor = bob.getByRole('textbox', { name: 'Write a post' });
		await reloadWithoutSaving(bob, title);
		expect(actions).toEqual([]);
		expect(draftActions).toEqual([]);

		// Saving must not publish the text, even to another writer in this scene.
		memberPlayStage(info, 'Save prose for the writer alone');
		const marker = uniqueLabel('d');
		const draft = `  *Unsent ${marker}*\n\nAprès la nuit…  `;
		await saveDraft(bob, draft, marker);
		await expectNotPublic(reader, world, [author, aliceAccount.did], [marker]);

		memberPlayStage(info, 'Check the owner cannot load another player’s draft');
		const ownerRead = await approvePosting(alice, aliceAccount, title);
		expect((await ownerRead.body()).includes(marker)).toBe(false);
		await expect(alicePosts.getByRole('article')).toHaveCount(0);
		await expectNoDraft(alice);

		// A later edit must not silently overwrite the saved copy on unload.
		memberPlayStage(info, 'Reload blank and explicitly restore exact prose');
		const writerRead = await reloadWithoutSaving(bob, title);
		expect((await writerRead.body()).includes(marker)).toBe(false);
		expect(draftActions).toEqual(['save']);
		await restoreProse(bob, bobAccount, draft);
		expect((await browserState(bob)).includes(marker)).toBe(false);

		memberPlayStage(info, 'Delete the saved copy without sending or restoring it');
		await bob.getByRole('button', { name: 'Delete saved draft', exact: true }).click();
		expect(draftActions).toEqual(['save', 'get']);
		await Promise.all([
			waitForAction(bob, draftMethod, 'delete'),
			bob.getByRole('button', { name: 'Confirm deletion', exact: true }).click()
		]);
		await expect(bob.getByRole('status').filter({ hasText: 'Saved draft deleted.' })).toBeVisible();
		await editor.fill('');
		await expectNoDraft(bob);
		expect(actions).toEqual([]);
		await bob.getByLabel('Posting as').selectOption('out-of-character');
		await editor.fill(text);
		const request = { count: 3, sides: 8, modifier: -2 };
		await attachRoll(bob, request);
		memberPlayStage(info, 'Send once and require a durable admission receipt');

		const [response] = await Promise.all([
			waitForAction(bob, postMethod, 'send'),
			editor.press('Control+Enter')
		]);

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

		const { read: readable, turn, bookmark } = await catchUp(alice, title);
		expect(bookmark).toBeUndefined();
		expect(turn.current === bobAccount.did && turn.revision === handoff.revision).toBe(true);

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

		memberPlayStage(info, 'Mark through the first place and reload without opening the scene');
		expect(marks, 'reading a page must not advance the bookmark').toBe(0);
		const place = page.places[0].place;
		const mark = alice.getByRole('button', { name: `Mark as read through place ${place.seq + 1}` });

		const [marked] = await Promise.all([
			waitForAction(alice, progressMethod, 'mark'),
			mark.click()
		]);

		expect(marked.request().postDataJSON().place).toEqual(place);
		const position: progress.MemberProgressOutput = await marked.json();
		expect(position.id === turn.id).toBe(true);
		expect(position.bookmark).toEqual(place);
		await expect(mark).toHaveCount(0);
		const ownerReload = ownerNavigation.length;
		await alice.reload();
		await expect(alice.getByRole('button', { name: 'View scene' })).toBeVisible();
		await expect(alice.getByText(text, { exact: true })).toHaveCount(0);

		memberPlayStage(info, 'Reload and check the same attempt explicitly');
		const playerReload = navigation.length;
		await bob.reload();
		await expect(bob).toHaveURL(play);
		await expect(editor).toHaveCount(0);
		await expect(bob.getByRole('button', { name: 'Check post status' })).toBeVisible();
		expect(actions).toEqual(['send']);

		const [checked] = await Promise.all([
			waitForAction(bob, postMethod, 'status'),
			bob.getByRole('button', { name: 'Check post status' }).click()
		]);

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
		expectNoSceneRead(navigation.slice(playerReload));
		const player = await catchUp(bob, title);
		expect(player.bookmark, 'the other reader’s mark is private').toBeUndefined();
		await expect(bob.getByRole('button', { name: 'Pass this turn' })).toBeVisible();
		await expect(
			bob.getByRole('region', { name: 'Write a post' }).getByText(name, { exact: true })
		).toBeVisible();
		await expect(editor).toHaveValue('');
		const story = `In the forest ${uniqueLabel('s')}`;
		await editor.fill(story);
		await editor.press('Control+a');
		await editor.press('Control+b');
		await bob.getByRole('button', { name: 'Full editor', exact: true }).click();
		await bob.getByRole('button', { name: 'Preview post' }).click();
		const preview = bob.getByRole('region', { name: 'Post preview' });
		await expect(preview.locator('strong')).toHaveText(story);
		await bob.getByRole('button', { name: 'Close full editor' }).click();
		await expect(editor).toHaveValue(`*${story}*`);
		expect((await browserState(bob)).includes(story)).toBe(false);
		expect(actions).toEqual(['send', 'status']);

		const [posted] = await Promise.all([
			waitForAction(bob, postMethod, 'send'),
			editor.press('Control+Enter')
		]);

		expect(posted.request().postDataJSON().memberCharacter === id).toBe(true);
		expect((await posted.json()).published).toBe(true);
		expect(actions).toEqual(['send', 'status', 'send']);

		memberPlayStage(info, 'Resume after the read mark with one new post and the next turn');
		expectNoSceneRead(ownerNavigation.slice(ownerReload));
		const resumed = await catchUp(alice, title);
		expect(resumed.turn.current === aliceAccount.did).toBe(true);
		await expect(alice.getByRole('button', { name: 'Pass this turn' })).toBeVisible();
		expect(resumed.bookmark).toEqual(place);
		await expect(article).toHaveCount(2);
		await alice.getByRole('button', { name: 'Jump to unread' }).click();
		await expect(alicePosts.getByText('Unread', { exact: true })).toBeFocused();
		await expectByline(alice, name, story);
		const admitted: scenes.ReadMemberSceneOutput = await resumed.read.json();

		// Reload alone would pass if drafts or marks were keyed to the browser session.
		memberPlayStage(info, 'Resume the saved place and draft in a fresh browser');
		const replyMarker = uniqueLabel('r');
		const reply = `  A reply ${replyMarker}…\n`;
		await attachRoll(alice, request);
		await saveDraft(alice, reply, replyMarker);
		const privatePlay = [...privateSheet, text, title, revised, story, marker, replyMarker];
		const device = await browser.newContext({ baseURL: app });
		let deviceUrls: string[];
		const deviceStates: string[] = [];
		const privateChoices: string[] = [];

		try {
			const other = await device.newPage();
			observeMemberPlay(other, info);
			deviceUrls = watchOwner(other);
			await other.goto('/sign-in');
			await signIn(other, aliceAccount);
			await assertMemberPlayAvailable(other, info, true);
			memberPlayStage(info, 'Choose unread private activity on Home and approve only that scene');

			const activityChoice = await readFromHome(
				other,
				aliceAccount,
				world,
				deviceUrls,
				admitted,
				place,
				privatePlay
			);

			privateChoices.push(...activityChoice.secrets);
			deviceStates.push(activityChoice.home, activityChoice.approval);
			memberPlayStage(info, 'Find the same scene through the roster and restore the saved draft');
			const rosterStart = deviceUrls.length;
			await other.goto(play);
			await selectListedWorld(other, aliceAccount, world, 'owner');
			await other.getByRole('button', { name: 'Find scenes', exact: true }).click();
			await other.getByRole('button', { name: 'Allow member access check' }).click();
			await consent(other, aliceAccount, true, '/play/continue');
			await other.getByRole('button', { name: 'Continue to scenes' }).click();
			await approveSceneRead(other, aliceAccount);
			expectNoSceneRead(deviceUrls.slice(rosterStart));
			const fresh = await catchUp(other, title);
			expect(fresh.bookmark).toEqual(place);
			await expect(other.getByRole('button', { name: 'Jump to unread' })).toBeVisible();
			await approvePosting(other, aliceAccount, title);
			expect(deviceUrls.includes(`${app}${draftMethod}`)).toBe(false);
			await restoreProse(other, aliceAccount, reply);
			// Quoting visible text must not replace the recovered draft or silently change its saved copy.
			const writer = other.getByRole('textbox', { name: 'Write a post' });
			const seen = deviceUrls.length;
			await other
				.getByRole('region', { name: 'Admitted posts' })
				.getByRole('article')
				.last()
				.getByRole('button', { name: 'Quote', exact: true })
				.click();
			await expect(writer).toBeFocused();
			expect((await writer.inputValue()) === `“${story}”\n\n${reply}`).toBe(true);
			expectNoSceneRead(deviceUrls.slice(seen));
			expect(deviceUrls.includes(`${app}${postMethod}`)).toBe(false);
			deviceStates.push(await browserState(other));
			await writer.fill('');

			memberPlayStage(info, 'Remove the assignment without changing the admitted speaker');
			privateChoices.push(await editScene(other, 'set', admitted));
			await expectByline(other, name, story);
			memberPlayStage(info, 'Read the saved draft in a closed scene without enabling posting');
			privateChoices.push(await editScene(other, 'close', admitted));
			await expectByline(other, name, story);
			await checkClosedDraft(other, reply);
			deviceStates.push(await browserState(other));
			memberPlayStage(
				info,
				'Reopen the scene with its original bylines and ordinary post controls'
			);
			privateChoices.push(await editScene(other, 'reopen', admitted));
			await expect(writer).toBeEditable();
			await expect(other.getByRole('button', { name: 'Post', exact: true })).toBeEnabled();
			await expect(other.getByRole('button', { name: 'Quote', exact: true }).last()).toBeEnabled();
			expect(deviceUrls.includes(`${app}${postMethod}`)).toBe(false);
			expect(deviceUrls.filter((url) => url === `${app}${draftMethod}`).length).toBe(2);
			deviceStates.push(await browserState(other));
		} finally {
			await device.close();
		}

		await bob.getByRole('button', { name: 'Write another post' }).click();
		await bob.reload();
		const reopened = await catchUp(bob, title);
		expect(reopened.turn.current === aliceAccount.did).toBe(true);
		await expectByline(bob, name, story);
		const composer = bob.getByRole('region', { name: 'Write a post' });
		await expect(composer.getByText('Narrate', { exact: true })).toBeVisible();
		await expect(composer.getByText(name, { exact: true })).toHaveCount(0);
		await expect(composer.getByRole('button', { name: 'Post', exact: true })).toBeEnabled();
		expect(actions).toEqual(['send', 'status', 'send']);

		await expect(alice.getByRole('textbox', { name: 'Write a post' })).toHaveValue(reply);
		expect(ownerNavigation.includes(`${app}${postMethod}`)).toBe(false);
		memberPlayStage(info, 'Skip an Away turn without returning the note until requested');
		const note = await goAway(alice, bob, bobAccount.did);
		expect(marks, 'jumping to unread must not mark new posts as read').toBe(1);
		const [current, ownerState] = await Promise.all([browserState(bob), browserState(alice)]);
		expect(draftActions).toEqual(['save', 'get', 'delete', 'get']);
		privatePlay.push(note, ...privateChoices);
		await expectNotPublic(reader, world, [author, aliceAccount.did], privatePlay);
		const urls = [...ownerNavigation, ...navigation, ...deviceUrls];

		const beforePosting = JSON.stringify(saved);

		for (const value of [
			world,
			turn.id,
			turn.sceneCid,
			turn.revision,
			player.turn.id,
			...privatePlay
		]) {
			expect(beforePosting.includes(value)).toBe(false);
			expect(current.includes(value)).toBe(false);
			expect(ownerState.includes(value)).toBe(false);
			expect(deviceStates.some((state) => state.includes(value))).toBe(false);
			expect(
				urls.some((url) => url.includes(value) || url.includes(encodeURIComponent(value)))
			).toBe(false);
		}

		expect(
			urls.some((url) =>
				/\/w\/|\/xrpc\/at\.motet\.pilot\.(getWorld|listScenes|getScene|createPost|getPublicCharacter|listCharacters|listWorldCharacters|createCharacter|sceneTurn|away)$/.test(
					new URL(url).pathname
				)
			)
		).toBe(false);
	} finally {
		await bobContext.close();
	}
});
