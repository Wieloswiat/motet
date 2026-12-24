import { expect, test, type Page, type Request } from '@playwright/test';
import { at_motet_pilot_away as away } from '@motet/lexicons';
import { expectActivity } from './activity-support.js';
import {
	app,
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	openPublicScene,
	post,
	projectionTimeout,
	signUp,
	uniqueLabel
} from './journey-support.js';

// Keep the members-only note out of browser artifacts.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

async function expectTurn(page: Page, did: string, label: 'Your turn' | 'Up next') {
	const cast = page.getByRole('region', { name: 'Cast', exact: true });
	const member = cast.getByRole('listitem').filter({ hasText: did });
	await expect(member.getByText(label, { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
}

async function followTurn(page: Page, actor: string, worldName: string) {
	const scene = page.url();
	const title = await page.getByRole('heading', { level: 1 }).innerText();
	const due = page.getByRole('region', { name: 'Cast', exact: true }).locator('time');
	await expect(due).toHaveText(/^Due .+/);
	const deadline = await due.innerText();
	const link = await expectActivity(page, '/', actor, 'Your turn');
	await expect(link).toContainText(worldName);
	await expect(link).toContainText(title);
	await expect(link.locator('time')).toBeVisible();
	await expect(link.locator('time')).toHaveText(deadline);

	// Loading the scene asks its tenor for this player's controls. A hover or
	// mouse press alone must not trigger the account-bound load.
	let loads = 0;

	function observe(request: Request) {
		if (request.url().startsWith(`${scene}/__data.json`)) loads++;
	}

	page.on('request', observe);

	try {
		await link.hover();
		await page.mouse.down();
		await expect(link).toBeFocused();
		expect(loads).toBe(0);
		await page.mouse.up();
		await expect(page).toHaveURL(scene);
		expect(loads).toBe(1);
	} finally {
		page.off('request', observe);
	}

	await expectTurn(page, actor, 'Your turn');
}

// A public cast entry or pending invitation must not reveal a note. Skipping an
// absent player must not give them the turn back until assigned or reached in order.
// A reminder inferred from the cast would still show after going Away or passing.
test('members request Away notes and see a skipped turn reassigned and advanced by an IC post', async ({
	page: owner,
	browser
}) => {
	test.setTimeout(180_000);
	const ownerErrors = collectBrowserErrors(owner);
	const playerContext = await browser.newContext({ baseURL: app });

	try {
		const player = await playerContext.newPage();
		const playerErrors = collectBrowserErrors(player);
		const [host, guest] = await Promise.all([signUp(owner), signUp(player)]);
		expect(host.did).not.toBe(guest.did);
		const world = await createWorld(owner, undefined, ownerErrors);
		await openPublicScene(owner, world, host, ownerErrors);
		const scene = owner.url();
		await owner.getByRole('button', { name: 'Edit cast', exact: true }).click();
		await owner.getByLabel('Add cast member').fill(guest.did);
		await owner.getByRole('button', { name: 'Save cast', exact: true }).click();
		await expect(owner.getByRole('status').filter({ hasText: 'Cast updated.' })).toBeVisible({
			timeout: projectionTimeout
		});
		await expectTurn(owner, host.did, 'Your turn');

		await followTurn(owner, host.did, world.name);
		const settings = owner.getByRole('link', { name: 'Your settings in this World' });
		await settings.click();
		const toggle = owner.getByRole('switch', { name: 'Away', exact: true });
		await toggle.click();
		const note = `Camping until the weekend ${uniqueLabel('n')}`;
		await owner.getByLabel('Note to the table').fill(note);
		await owner.getByRole('button', { name: 'Share Away status' }).click();
		await expect(owner.getByText('You’re away. Your turns are skipped.')).toBeVisible({
			timeout: interactionTimeout
		});
		await owner
			.getByRole('navigation', { name: 'World', exact: true })
			.getByRole('link', { name: 'Members', exact: true })
			.click();
		await owner.getByLabel('Player handle or DID', { exact: true }).fill(guest.did);
		await owner.getByRole('button', { name: 'Invite player' }).click();
		await expect(owner.getByRole('button', { name: 'Cancel invitation' })).toBeVisible({
			timeout: interactionTimeout
		});

		const endpoint = `${app}/xrpc/${away.AwayNsid}`;

		const refused = await player.request.post(endpoint, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': guest.did },
			data: { actor: guest.did, world: world.did, action: 'list' }
		});

		expect(refused.status(), 'an invited cast member has not joined yet').toBe(403);
		expect((await refused.body()).includes(note)).toBe(false);

		let awayRequests = 0;
		player.on('request', (request) => {
			if (request.url() === endpoint) awayRequests++;
		});
		const invitation = await expectActivity(player, '/inbox', guest.did, 'Invitation', [note]);
		await expect(invitation).toContainText(world.name);
		await invitation.click();
		await expect(player).toHaveURL(owner.url());
		await player.getByRole('button', { name: 'Accept invitation' }).click();
		const show = player.getByRole('button', { name: 'Show away players' });
		await expect(show).toBeVisible({ timeout: interactionTimeout });
		expect(awayRequests, 'joining must not fetch Away notes').toBe(0);
		await expect(player.getByText(note)).toHaveCount(0);
		await show.click();
		const list = player.getByRole('region', { name: 'Away players' });
		const entry = list.getByRole('listitem').filter({ hasText: host.did });
		await expect(entry.getByText(note, { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		await expectActivity(owner, '/', host.did, null, [note]);
		await owner.goto(scene);
		await expectTurn(owner, guest.did, 'Up next');
		const assign = owner.getByRole('combobox', { name: 'Assign turn to' });
		await expect(assign.getByRole('option').filter({ hasText: guest.did })).toHaveCount(1);
		await expect(assign.getByRole('option').filter({ hasText: host.did })).toHaveCount(0);
		await settings.click();
		await expect(toggle).toBeChecked({ timeout: interactionTimeout });
		await toggle.click();
		await expect(toggle).not.toBeChecked({ timeout: interactionTimeout });
		await list.getByRole('button', { name: 'Refresh away players' }).click();
		await expect(list.getByText('Nobody is away.')).toBeVisible({ timeout: interactionTimeout });

		await Promise.all([owner.goto(scene), player.goto(scene)]);
		await expectTurn(owner, guest.did, 'Up next');
		await expectTurn(player, guest.did, 'Your turn');
		await expect(player.getByRole('combobox', { name: 'Assign turn to' })).toHaveCount(0);
		await assign.selectOption(host.did);
		await owner.getByRole('button', { name: 'Assign turn', exact: true }).click();
		await expectTurn(owner, host.did, 'Your turn');
		const refresh = player.getByRole('button', { name: 'Refresh turn' });
		await refresh.click();
		await expectTurn(player, host.did, 'Up next');

		const message = `I light the beacon. ${uniqueLabel('p')}`;
		await owner.getByLabel('Posting as').selectOption({ label: 'In character' });
		const receipt = await post(owner, message);
		expect(['admitted', 'pending']).toContain(receipt.status);
		await expect(
			owner.getByRole('region', { name: 'Admitted posts' }).getByRole('article')
		).toContainText(message, { timeout: projectionTimeout });
		await expectTurn(owner, guest.did, 'Up next');
		await refresh.click();
		await expectTurn(player, guest.did, 'Your turn');
		await followTurn(player, guest.did, world.name);
		await player.getByRole('button', { name: 'Pass this turn' }).click();
		await expectTurn(player, host.did, 'Up next');
		await expectActivity(player, '/', guest.did, null);
		await owner.getByRole('button', { name: 'Refresh turn' }).click();
		await expectTurn(owner, host.did, 'Your turn');
		expect(ownerErrors.errors).toEqual([]);
		expect(playerErrors.errors).toEqual([]);
	} finally {
		await playerContext.close();
	}
});
