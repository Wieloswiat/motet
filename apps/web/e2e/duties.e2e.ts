import { expect, test, type Page } from '@playwright/test';
import { at_motet_pilot_campaign as campaign } from '@motet/lexicons';
import { app, createWorld, interactionTimeout, signUp, uniqueLabel } from './journey-support.js';
import { expectNotPublic } from './member-play-support.js';

// Even in a public World, neither audience's campaign belongs in a browser artifact.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

function visit(page: Page, name: 'Members' | 'Manage' | 'Campaign') {
	return page
		.getByRole('navigation', { name: 'World', exact: true })
		.getByRole('link', { name, exact: true })
		.click();
}

function book(page: Page) {
	return page.getByRole('region', { name: 'Campaign', exact: true });
}

async function openSession(page: Page) {
	await book(page)
		.getByRole('button', { name: /Sessions/ })
		.click();
	await book(page)
		.getByRole('button', { name: /Night watch/ })
		.click();

	return book(page).getByRole('region', { name: 'Attendance' });
}

async function campaignReply(page: Page, name: string, actor: string) {
	const [reply] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${campaign.CampaignNsid}`, { timeout: interactionTimeout }),
		book(page).getByRole('button', { name, exact: true }).click()
	]);

	expect(await reply.request().headerValue('X-Motet-Account')).toBe(actor);
	expect(reply.headers()['cache-control']).toBe('private, no-store');

	return reply;
}

async function createEntry(
	page: Page,
	actor: string,
	kind: 'session' | 'note',
	title: string,
	body: string
) {
	const panel = book(page);
	await panel
		.getByRole('button', { name: kind === 'session' ? 'New session' : 'New GM note' })
		.click();
	await panel.getByLabel('Title', { exact: true }).fill(title);

	if (kind === 'session')
		await panel.getByLabel('Starts at (device time)').fill('2040-01-21T19:00');
	await panel.getByLabel('Text', { exact: true }).fill(body);
	const reply = await campaignReply(page, `Save ${kind}`, actor);
	expect(reply.status()).toBe(200);
	const result: campaign.CampaignOutput = await reply.json();
	const entry = result.entries.find((item) => item.content.title === title);

	if (!entry) throw new Error(`Missing saved ${kind}`);
	await expect(panel.getByRole('status')).toHaveText('Saved.');

	return entry.id;
}

async function checkBrowser(page: Page, secrets: string[]) {
	const state = await page.evaluate(() =>
		JSON.stringify([localStorage, sessionStorage, history.state, location.href, document.referrer])
	);

	expect(
		secrets.some((value) => state.includes(value)),
		'campaign data in browser state'
	).toBe(false);
}

// Hiding the GM button would not stop a former Lore editor saving a still-open note.
// Revoking their duties must not remove them from the table or withdraw their RSVP.
test('a revoked co-GM loses the open note but keeps their place at the session', async ({
	page: owner,
	browser,
	request
}) => {
	test.setTimeout(180_000);
	const context = await browser.newContext({ baseURL: app, viewport: { width: 390, height: 844 } });

	try {
		const player = await context.newPage();
		const [host, member] = await Promise.all([signUp(owner), signUp(player)]);
		const world = await createWorld(owner);
		await visit(owner, 'Members');
		await owner.getByLabel('Player handle or DID', { exact: true }).fill(member.did);
		await owner.getByRole('button', { name: 'Invite player' }).click();
		await expect(owner.getByRole('button', { name: 'Cancel invitation' })).toBeVisible({
			timeout: interactionTimeout
		});
		await player.goto(owner.url());
		await player.getByRole('button', { name: 'Accept invitation' }).click();
		await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		const urls: string[] = [];

		for (const page of [owner, player]) {
			page.on('request', (request) => urls.push(request.url()));
			page.on('framenavigated', (frame) => urls.push(frame.url()));
		}

		await visit(owner, 'Campaign');
		await book(owner)
			.getByRole('button', { name: /Sessions/ })
			.click();
		const session = uniqueLabel('s');
		const meeting = uniqueLabel('m');

		const sessionId = await createEntry(
			owner,
			host.did,
			'session',
			`Night watch ${session}`,
			`Meet by the gate. ${meeting}`
		);

		await book(owner).getByRole('button', { name: 'GM notes' }).click();
		const title = uniqueLabel('n');
		const clue = uniqueLabel('c');

		const noteId = await createEntry(
			owner,
			host.did,
			'note',
			`False trail ${title}`,
			`The guard is a decoy. ${clue}`
		);

		const hidden = [title, clue, noteId];
		const edit = uniqueLabel('e');
		const secrets = [...hidden, edit, session, meeting, sessionId];
		await checkBrowser(owner, secrets);

		await visit(player, 'Campaign');
		const attendance = await openSession(player);
		await expect(book(player).getByRole('button', { name: 'GM notes' })).toHaveCount(0);
		const answer = await campaignReply(player, 'Going', member.did);
		expect(answer.status()).toBe(200);
		const text = await answer.text();
		expect(
			hidden.some((value) => text.includes(value)),
			'GM note in a member response'
		).toBe(false);
		const going = attendance.getByRole('button', { name: 'Going', exact: true, pressed: true });
		await expect(going).toBeVisible();
		await checkBrowser(player, secrets);
		await book(owner).getByRole('button', { name: 'Member entries' }).click();
		const roster = await openSession(owner);
		await expect(roster).toContainText(`Going (1): ${member.did}`);

		await visit(owner, 'Manage');
		await owner.getByRole('button', { name: 'GM desk', exact: true }).click();
		await owner.getByRole('button', { name: 'Manage co-GMs' }).click();
		const roles = owner.getByRole('region', { name: 'Co-GMs', exact: true });
		await roles.getByRole('combobox', { name: 'Choose a member' }).selectOption(member.did);
		await roles.getByRole('checkbox', { name: /^Lore/ }).check();
		await roles.getByRole('button', { name: 'Review changes' }).click();
		await roles.getByRole('button', { name: 'Confirm duties' }).click();
		await expect(owner.getByText('GM duties saved.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		await book(player).getByRole('button', { name: 'Refresh' }).click();
		await book(player).getByRole('button', { name: 'GM notes' }).click();
		await book(player)
			.getByRole('button', { name: /False trail/ })
			.click();
		await book(player).getByRole('button', { name: 'Edit note' }).click();
		const body = book(player).getByLabel('Text', { exact: true });
		expect((await body.inputValue()).includes(clue), 'Lore editor can read the original note').toBe(
			true
		);
		await body.fill(`Change the patrol. ${edit}`);
		await checkBrowser(player, secrets);

		await roles.getByRole('button', { name: 'Edit duties' }).click();
		await roles.getByRole('button', { name: 'Revoke all duties' }).click();
		await roles.getByRole('button', { name: 'Confirm revocation' }).click();
		await expect(owner.getByText('GM duties revoked.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		for (const action of ['Save note', 'Open GM notes']) {
			const denied = await campaignReply(player, action, member.did);
			expect(denied.status()).toBe(403);
			const refusal = await denied.text();
			expect(
				secrets.some((value) => refusal.includes(value)),
				'note in refusal'
			).toBe(false);
			await expect(book(player).getByRole('alert')).toContainText(
				'Couldn’t confirm access to GM notes.'
			);
			await expect(body).toHaveCount(0);
			await expect(book(player).getByText(/False trail/)).toHaveCount(0);
		}

		await book(player).getByRole('button', { name: 'Member entries' }).click();
		await openSession(player);
		await expect(going).toBeVisible();
		await expect(book(player).getByRole('button', { name: 'GM notes' })).toHaveCount(0);

		await checkBrowser(player, secrets);
		await visit(owner, 'Campaign');
		await book(owner).getByRole('button', { name: 'GM notes' }).click();
		await book(owner)
			.getByRole('button', { name: /False trail/ })
			.click();
		expect(
			(await book(owner).getByRole('article').innerText()).includes(clue),
			'revoked edit must not replace the original'
		).toBe(true);
		expect(
			secrets.some((value) => urls.some((url) => url.includes(value))),
			'campaign data in navigation or request URLs'
		).toBe(false);
		await expectNotPublic(request, world.did, [host.did, member.did], secrets);
	} finally {
		await context.close();
	}
});
