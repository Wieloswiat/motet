import { expect, test, type Locator, type Page } from '@playwright/test';
import {
	at_motet_pilot_memberoverview as overview,
	at_motet_pilot_openandselectmemberscene as open,
	at_motet_pilot_openmembersscene as stage,
	at_motet_pilot_reentermembersworld as access
} from '@motet/lexicons';
import { app, interactionTimeout, signUp, uniqueLabel } from './journey-support.js';
import {
	assertMemberPlayAvailable,
	createMembersWorld,
	expectNotPublic,
	joinByInvitation,
	memberPlayStage,
	observeMemberPlay,
	reviewScene,
	selectListedWorld
} from './member-play-support.js';
import { consent } from './members-world-support.js';

const play = `${app}/play/continue`;
const check = 'Check access to open scenes';
const reenter = `${app}/xrpc/${access.ReenterMembersWorldNsid}`;
const prepare = `${app}/xrpc/${stage.OpenMembersSceneNsid}`;
const dispatch = `${app}/xrpc/${open.OpenAndSelectMemberSceneNsid}`;

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

function button(page: Page | Locator, name: string) {
	return page.getByRole('button', { name, exact: true });
}

async function action(
	page: Page,
	actor: string,
	url: string,
	run: () => Promise<void>,
	status = 200
) {
	const [reply] = await Promise.all([
		page.waitForResponse(url, { timeout: interactionTimeout }),
		run()
	]);

	expect(reply.status()).toBe(status);
	expect(reply.headers()['cache-control']).toBe('private, no-store');
	expect(reply.request().method()).toBe('POST');
	expect((await reply.request().headerValue('X-Motet-Account')) === actor).toBe(true);

	return reply;
}

async function checkAccess(page: Page, actor: string, world: string) {
	await expect(button(page, check)).toBeEnabled({ timeout: interactionTimeout });
	await expect(button(page, 'Open a scene')).toHaveCount(0);
	const reply = await action(page, actor, reenter, () => button(page, check).click());
	const input: access.ReenterMembersWorldInput = reply.request().postDataJSON();
	expect(input.world === world && input.resume === 'play').toBe(true);
}

function scene() {
	return { title: uniqueLabel('t'), label: uniqueLabel('l') };
}

async function draft(
	page: Page,
	actor: string,
	world: string,
	cast: string,
	{ title, label }: ReturnType<typeof scene>
) {
	await checkAccess(page, actor, world);
	const reply = await action(page, actor, prepare, () => reviewScene(page, title, cast, label));
	const { attempt }: stage.OpenMembersSceneOutput = await reply.json();

	if (!attempt) throw new Error('Missing reviewed scene');

	return attempt;
}

async function openAndCancelSelection(page: Page, actor: string, attempt: string) {
	const reply = await action(page, actor, dispatch, () => button(page, 'Open scene').click());
	expect(reply.request().postDataJSON().attempt === attempt).toBe(true);
	const result: open.OpenAndSelectMemberSceneOutput = await reply.json();
	expect(result.opened && result.pending?.status === 'selected').toBe(true);
	await page.getByRole('link', { name: 'Continue to scene' }).click();
	await expect(button(page, 'View scene')).toBeVisible();
	await button(page, 'Cancel request').click();
	await expect(page.getByLabel('World DID')).toBeVisible();
}

// Only retain counts and a leak verdict, not account-provider URLs.
function watch(owner: Page, player: Page, secrets: string[]) {
	const observed = { leaked: false, checks: 0, writes: 0, reads: 0 };

	function inspect(url: string) {
		observed.leaked ||= secrets.some((value) => url.includes(value));
	}

	for (const page of [owner, player]) {
		page.on('framenavigated', (frame) => inspect(frame.url()));
		page.on('request', (request) => {
			const url = request.url();
			inspect(url);

			if (page === player && url === reenter) observed.checks++;
			else if (url === prepare || url === dispatch) observed.writes++;
			else if (url === `${app}/xrpc/at.motet.pilot.readMemberScene`) observed.reads++;
		});
	}

	return observed;
}

async function expectPrivate(page: Page, secrets: string[]) {
	const state = await page.evaluate(() =>
		JSON.stringify([localStorage, sessionStorage, history.state, location.href, document.referrer])
	);

	expect(
		secrets.some((value) => state.includes(value)),
		'browser state'
	).toBe(false);
}

// A provider approval can outlive a Scenes appointment. Checking only at review
// would let a former co-GM dispatch the second scene from their still-open tab.
test('only a current Scenes co-GM can open with their own approval; the owner keeps access', async ({
	page: owner,
	browser,
	request
}, info) => {
	test.skip(
		process.env.MOTET_E2E_MEMBERS_PLAY !== 'enabled',
		'Needs the controlled member play runtime.'
	);
	test.setTimeout(360_000);
	const context = await browser.newContext({ baseURL: app, viewport: { width: 390, height: 844 } });

	try {
		memberPlayStage(info, 'Create two accounts and join by invitation');
		const player = await context.newPage();
		observeMemberPlay(owner, info);
		observeMemberPlay(player, info);
		const [host, member] = await Promise.all([signUp(owner), signUp(player)]);
		await Promise.all([
			assertMemberPlayAvailable(owner, info, true),
			assertMemberPlayAvailable(player, info, true)
		]);
		const world = await createMembersWorld(owner, host);
		const first = scene();
		const second = scene();
		const last = scene();
		const prose = [first, second, last].flatMap(({ title, label }) => [title, label]);
		const secrets = [...prose, world, encodeURIComponent(world)];
		const observed = watch(owner, player, secrets);

		await joinByInvitation(owner, player, world, member);
		const nav = player.getByRole('navigation', { name: 'World', exact: true });
		await expect(nav).toBeVisible();
		await expect(button(player, check)).toHaveCount(0);

		memberPlayStage(info, 'Assign only Scenes in the private World');
		await owner.goto(play);
		await selectListedWorld(owner, host, world, 'owner');
		await button(owner, 'Manage World').click();
		await button(owner, 'GM desk').click();
		await button(owner, 'Manage co-GMs').click();
		const roles = owner.getByRole('region', { name: 'Co-GMs', exact: true });
		await roles.getByRole('combobox', { name: 'Choose a member' }).selectOption(member.did);
		await roles.getByRole('checkbox', { name: /^Scenes/ }).check();
		await button(roles, 'Review changes').click();
		await button(roles, 'Confirm duties').click();
		await expect(owner.getByText('GM duties saved.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		memberPlayStage(info, 'Request opening permission from the member’s provider');

		const refresh = await action(
			player,
			member.did,
			`${app}/xrpc/${overview.MemberOverviewNsid}`,
			() => button(player, 'Refresh membership').click()
		);

		const table: overview.MemberOverviewOutput = await refresh.json();
		expect(table.world === world && table.actor === member.did && !table.owner).toBe(true);
		expect(table.duties?.length === 1 && table.duties[0] === 'scenes').toBe(true);
		await expect(button(player, 'GM desk')).toBeVisible();
		await expect(button(player, 'Manage World')).toHaveCount(0);
		expect(observed.checks).toBe(0);
		await checkAccess(player, member.did, world);
		await consent(player, member, true, '/play/continue', false);
		await selectListedWorld(player, member, world, 'member');
		await expect(button(player, check)).toBeVisible();
		expect(observed.checks).toBe(1);
		expect(observed.writes).toBe(0);

		memberPlayStage(info, 'Open as a member without reading the scene');
		const opened = await draft(player, member.did, world, host.did, first);
		await openAndCancelSelection(player, member.did, opened);
		await selectListedWorld(player, member, world, 'member');
		const staged = await draft(player, member.did, world, host.did, second);
		expect(staged !== opened).toBe(true);

		memberPlayStage(info, 'Revoke Scenes after review and refuse the original opening and retry');
		await button(roles, 'Edit duties').click();
		await button(roles, 'Revoke all duties').click();
		await button(roles, 'Confirm revocation').click();
		await expect(owner.getByText('GM duties revoked.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		const denied = await action(
			player,
			member.did,
			dispatch,
			() => button(player, 'Open scene').click(),
			404
		);

		expect(denied.request().postDataJSON().attempt === staged).toBe(true);
		expect((await denied.json()).error === 'NotFound').toBe(true);
		await expect(button(player, 'Check draft access')).toBeDisabled();
		await expect(button(player, 'Retry the same opening')).toBeDisabled();
		const visible = await player.locator('main').textContent();
		expect(visible?.includes(second.title) || visible?.includes(second.label)).toBe(false);

		// The old tab can't retry after losing the duty. The server must also
		// refuse the exact request, even with its original account and consent.
		const replay = await player.request.post(dispatch, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': member.did },
			data: denied.request().postDataJSON()
		});

		expect(replay.status()).toBe(404);
		expect(replay.headers()['cache-control']).toBe('private, no-store');
		expect((await replay.json()).error === 'NotFound').toBe(true);

		await expectPrivate(player, secrets);
		player.once('dialog', (dialog) => dialog.accept());
		await player.reload();
		await button(player, 'Cancel request').click();
		await expect(player.getByLabel('World DID')).toBeVisible();
		await selectListedWorld(player, member, world, 'member');
		await expect(nav).toBeVisible();
		await expect(button(player, check)).toHaveCount(0);
		await expect(button(player, 'GM desk')).toHaveCount(0);

		const refused = await player.request.post(reenter, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': member.did },
			data: { world, resume: 'play' }
		});

		expect(refused.status()).toBe(404);
		expect(refused.headers()['cache-control']).toBe('private, no-store');
		expect((await refused.json()).error === 'NotFound').toBe(true);

		memberPlayStage(info, 'Open as owner and check the member directory for unintended scenes');
		await button(owner, 'Back to World').click();
		const retained = await draft(owner, host.did, world, member.did, last);
		await openAndCancelSelection(owner, host.did, retained);
		await button(player, 'Find scenes').click();
		const choices = player.getByRole('region', { name: 'Shared scenes' }).getByRole('button');
		await expect(choices).toHaveCount(2, { timeout: interactionTimeout });
		const labels = (await choices.allTextContents()).map((label) => label.trim());
		expect(labels.includes(first.label) && labels.includes(last.label)).toBe(true);
		expect(observed.reads).toBe(0);
		expect(observed.leaked, 'private data in URLs').toBe(false);
		await Promise.all([expectPrivate(owner, secrets), expectPrivate(player, secrets)]);
		await expectNotPublic(request, world, [host.did, member.did], prose);
	} finally {
		await context.close();
	}
});
