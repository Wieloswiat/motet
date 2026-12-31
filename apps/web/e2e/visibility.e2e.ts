import {
	at_motet_pilot_convertworld as conversion,
	at_motet_pilot_getrecordversion as version,
	at_motet_pilot_getscene as sceneApi,
	at_motet_pilot_memberhistory as historyApi,
	at_motet_pilot_membership as membership,
	at_motet_pilot_post as record,
	at_motet_pilot_readmemberscene as read,
	at_motet_pilot_rosterconsent as sharing,
	at_motet_pilot_search as search
} from '@motet/lexicons';
import { expect, test, type APIRequestContext, type Locator, type Page } from '@playwright/test';
import {
	app,
	createWorld,
	interactionTimeout,
	openPublicScene,
	pds,
	post,
	projectionTimeout,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';
import {
	approveSceneRead,
	assertMemberPlayAvailable,
	expectNotPublic,
	memberPlayStage,
	observeMemberPlay,
	reviewScene,
	selectListedWorld
} from './member-play-support.js';
import { consent } from './members-world-support.js';

const convert = `${app}/xrpc/${conversion.ConvertWorldNsid}`;
const earlier = `${app}/xrpc/${historyApi.MemberHistoryNsid}`;
const members = `${app}/xrpc/${membership.MembershipNsid}`;
const roster = `${app}/xrpc/${sharing.RosterConsentNsid}`;
const view = `${app}/xrpc/${read.ReadMemberSceneNsid}`;
const play = `${app}/play/continue`;

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

function button(page: Page | Locator, name: string) {
	return page.getByRole('button', { name, exact: true });
}

function tab(owner: Page, name: string) {
	return owner
		.getByRole('navigation', { name: 'World', exact: true })
		.getByRole('link', { name, exact: true });
}

async function action(control: Locator, url: string, actor: string, status = 200) {
	const [reply] = await Promise.all([
		control.page().waitForResponse(url, { timeout: interactionTimeout }),
		control.click({ timeout: interactionTimeout })
	]);

	expect(reply.status()).toBe(status);
	expect(reply.headers()['cache-control']).toBe('private, no-store');
	expect(reply.request().method()).toBe('POST');
	expect((await reply.request().headerValue('X-Motet-Account')) === actor).toBe(true);

	return reply;
}

async function publicPlay(owner: Page, player: Page, host: Account, guest: Account) {
	const created = await createWorld(owner);
	const scene = await openPublicScene(owner, created, host);
	const title = (await owner.getByRole('heading', { level: 1 }).textContent())?.trim();

	if (!title) throw new Error('Public scene has no title');
	await button(owner, 'Edit cast').click();
	await owner.getByLabel('Add cast member').fill(guest.did);
	await button(owner, 'Save cast').click();
	await expect(owner.getByText('Cast updated.', { exact: true })).toBeVisible({
		timeout: projectionTimeout
	});
	const body = uniqueLabel('p');
	const { uri, cid } = await post(owner, body);
	await expect(
		owner.getByRole('region', { name: 'Admitted posts' }).getByRole('article')
	).toContainText(body, { timeout: projectionTimeout });

	const sceneUrl = owner.url();
	await tab(owner, 'Members').click();
	await owner.getByLabel('Player handle or DID', { exact: true }).fill(guest.did);
	const invitation = await action(button(owner, 'Invite player'), members, host.did);
	const invited: membership.MembershipInput = invitation.request().postDataJSON();
	expect(invited.membersOnly === false && invited.action === 'invite' && !!invited.op).toBe(true);
	await expect(button(owner, 'Cancel invitation')).toBeVisible({ timeout: interactionTimeout });
	await player.goto(owner.url());
	await button(player, 'Accept invitation').click();
	await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});

	return { world: created.did, scene, title, body, uri, cid, sceneUrl, invited };
}

type PublicPlay = Awaited<ReturnType<typeof publicPlay>>;

// Probe the very same scene, admission and author pins before and after the change.
async function publicReads(reader: APIRequestContext, prior: PublicPlay) {
	const { world, scene, uri, cid, body } = prior;
	const url = `${app}/xrpc/${sceneApi.GetSceneNsid}`;
	const params = { actor: world, scene };
	const reply = await reader.get(url, { params });
	expect(reply.status()).toBe(200);
	const page: sceneApi.GetSceneOutput = await reply.json();
	expect(page.posts.length).toBe(1);
	const [first] = page.posts;
	expect(first.uri === uri && first.cid === cid).toBe(true);

	async function check(restricted: boolean) {
		for (const address of [new URL('.', prior.sceneUrl).href, prior.sceneUrl]) {
			const html = await reader.get(address);
			expect(html.status()).toBe(restricted ? 404 : 200);

			if (restricted) {
				const text = await html.text();
				expect(text.includes(body) || text.includes(prior.title)).toBe(false);
			}
		}

		for (const kind of ['posts', 'scenes']) {
			const result = await reader.get(`${app}/xrpc/${search.SearchNsid}`, {
				params: { kind, world }
			});

			expect(result.status()).toBe(200);
			const { hits }: search.SearchOutput = await result.json();
			expect(hits.length, kind).toBe(restricted ? 0 : 1);

			if (!restricted) expect(hits[0].uri === (kind === 'posts' ? uri : page.scene.uri)).toBe(true);
		}

		for (const pin of [page.scene, first.admission, first]) {
			const exact = await reader.get(`${app}/xrpc/${version.GetRecordVersionNsid}`, {
				params: { uri: pin.uri, cid: pin.cid }
			});

			expect(exact.status()).toBe(restricted ? 404 : 200);

			if (restricted) expect((await exact.json()).error === 'NotFound').toBe(true);
		}
	}

	await check(false);

	return async () => {
		const hidden = await reader.get(url, { params });
		expect(hidden.status()).toBe(404);
		expect((await hidden.json()).error === 'NotFound').toBe(true);
		await check(true);

		// Motet can deny a lookup, not recall what was published at the player's host.
		const raw = await reader.get(`${pds}/xrpc/com.atproto.repo.getRecord`, {
			params: {
				repo: first.author,
				collection: record.PostNsid,
				rkey: uri.slice(uri.lastIndexOf('/') + 1)
			}
		});

		expect(raw.status()).toBe(200);
		const original = await raw.json();
		expect(original.cid === cid && original.value.body === body).toBe(true);
	};
}

async function loseCompletion(
	owner: Page,
	actor: string,
	world: string,
	checkRestricted: () => Promise<void>
) {
	await tab(owner, 'Manage').click();
	await button(owner, 'Make members-only').click({ timeout: interactionTimeout });
	const eligibility = await action(button(owner, 'Check eligibility'), convert, actor);
	const current: conversion.ConvertWorldOutput = await eligibility.json();
	expect(current.world === world && current.actor === actor && current.phase === 'public').toBe(
		true
	);
	const warning = owner.getByText('Anyone can still download');
	await expect(warning).toBeVisible();
	await expect(warning).toContainText(
		'ATProto endpoints, including those Motet operates. Copies cannot be recalled.'
	);
	await expect(warning).toContainText('Public posts already sent may still appear.');
	const confirm = button(owner, 'Make permanently members-only');
	await expect(confirm).toBeDisabled();
	await owner.getByRole('checkbox', { name: /I understand this is permanent/ }).check();

	let operation: string | undefined;
	let lost = false;
	await owner.route(convert, async (route) => {
		expect((await route.request().headerValue('X-Motet-Account')) === actor).toBe(true);
		const input: conversion.ConvertWorldInput = route.request().postDataJSON();
		expect(input.actor === actor && input.world === world && !!input.op).toBe(true);

		if (!operation) {
			expect(
				input.action === 'convert' && input.acknowledge && input.revision === current.revision
			).toBe(true);
			operation = input.op;
		} else expect(input.action === 'resume' && input.op === operation).toBe(true);

		const response = await route.fetch({ maxRedirects: 0, timeout: interactionTimeout });
		expect(response.status()).toBe(200);
		expect(response.headers()['cache-control']).toBe('private, no-store');
		const receipt: conversion.ConvertWorldOutput = await response.json();
		expect(receipt.actor === actor && receipt.world === world && receipt.op === operation).toBe(
			true
		);

		if (receipt.phase === 'membersOnly') {
			lost = true;
			await response.dispose();
			await route.abort();
		} else {
			expect(receipt.phase === 'checking' || receipt.phase === 'closing').toBe(true);
			await route.fulfill({ response });
			await response.dispose();
		}
	});
	await confirm.click();
	const resume = button(owner, 'Continue change');
	const status = button(owner, 'Check status');
	// Earlier publications can still be draining. Only continue an acknowledged operation.
	await expect
		.poll(
			async () => {
				if (await resume.isVisible()) await resume.click();

				return status.isVisible();
			},
			{ timeout: projectionTimeout }
		)
		.toBe(true);
	await owner.unroute(convert);
	expect(lost).toBe(true);
	await expect(owner.getByText(/couldn’t confirm the change/)).toBeVisible();
	await expect(owner.getByRole('link', { name: 'Continue to private play' })).toHaveCount(0);
	// A dropped reply might be the owner's last request. Recovery must not be what hides the posts.
	await checkRestricted();
	const checked = await action(status, convert, actor);
	const result: conversion.ConvertWorldOutput = await checked.json();
	expect(checked.request().postDataJSON().action === 'status').toBe(true);
	expect(result.op === operation && result.world === world && result.phase === 'membersOnly').toBe(
		true
	);
	await owner.getByRole('link', { name: 'Continue to private play' }).click();
	await expect(owner).toHaveURL(play);
}

async function openPrivate(
	owner: Page,
	host: Account,
	world: string,
	guest: string,
	title: string
) {
	const check = button(owner, 'Check access to open scenes');
	await selectListedWorld(owner, host, world, 'owner');
	await check.click({ timeout: interactionTimeout });
	await consent(owner, host, true, '/play/continue', false);
	await selectListedWorld(owner, host, world, 'owner');
	await check.click({ timeout: interactionTimeout });
	await reviewScene(owner, title, guest);
	await button(owner, 'Open scene').click();
	await owner
		.getByRole('link', { name: 'Continue to scene' })
		.click({ timeout: interactionTimeout });
	await approveSceneRead(owner, host);
	const reply = await action(button(owner, 'View scene'), view, host.did);
	const fresh: read.ReadMemberSceneOutput = await reply.json();
	expect(fresh.title === title && fresh.places.length === 0).toBe(true);
	await expect(owner.getByRole('region', { name: 'Admitted posts' })).toBeVisible({
		timeout: interactionTimeout
	});
	const heading = await owner.getByRole('heading', { level: 1 }).textContent();
	expect(heading?.trim() === title).toBe(true);
	await button(owner, 'Overview').click();
}

async function checkHistory(
	player: Page,
	guest: Account,
	prior: PublicPlay,
	reader: APIRequestContext
) {
	await player.goto(play);
	await selectListedWorld(player, guest, prior.world, 'member');
	const section = player.getByRole('region', { name: 'Earlier scenes', exact: true });
	await expect(section).toBeVisible({ timeout: interactionTimeout });
	const directory = await action(button(section, 'Browse earlier scenes'), earlier, guest.did);
	const { scenes }: historyApi.MemberHistoryOutput = await directory.json();
	expect(scenes.some(({ scene, title }) => scene === prior.scene && title === prior.title)).toBe(
		true
	);
	const entry = button(section, prior.title);
	await expect(entry).toBeVisible({ timeout: interactionTimeout });
	const reply = await action(entry, earlier, guest.did);
	const data: historyApi.MemberHistoryInput = reply.request().postDataJSON();
	expect(data.actor === guest.did && data.world === prior.world && data.scene === prior.scene).toBe(
		true
	);
	await expect(section.getByText(/^Read only/)).toBeVisible();
	await expect(section.getByRole('article')).toContainText(prior.body);
	await expect(section.getByRole('textbox')).toHaveCount(0);
	await expect(button(player, 'Enable posting')).toHaveCount(0);

	const options = {
		headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': guest.did },
		data
	};

	const anonymous = await reader.post(earlier, options);
	expect(anonymous.status()).toBe(401);

	return async () => {
		const denied = await action(button(section, 'Back to earlier scenes'), earlier, guest.did, 403);
		expect((await denied.json()).error === 'Forbidden').toBe(true);
		await expect(player.getByText(/World access could not be confirmed/)).toBeVisible();
		await expect(section).toHaveCount(0);
		const visible = await player.locator('main').textContent();
		expect(visible?.includes(prior.body) || visible?.includes(prior.title)).toBe(false);

		// Knowing the old key must not bypass the lost directory access.
		const stale = await player.request.post(earlier, options);
		expect(stale.status()).toBe(403);
		expect(stale.headers()['cache-control']).toBe('private, no-store');
		expect((await stale.json()).error === 'Forbidden').toBe(true);
		expect((await stale.body()).includes(prior.body)).toBe(false);
	};
}

// A lost completion must not reopen public access. Old links must stop working
// without deleting the original public records or granting permanent history access.
test('only current members can read earlier scenes after a lost conversion reply', async ({
	page: owner,
	browser,
	request: reader
}, info) => {
	test.skip(
		process.env.MOTET_TEST_WORLD_CONVERSION !== 'true',
		'Needs the isolated conversion runtime.'
	);
	test.setTimeout(420_000);
	const context = await browser.newContext({ baseURL: app, viewport: { width: 390, height: 844 } });

	try {
		memberPlayStage(info, 'Create two accounts, cast and post publicly, then join by invitation');
		const player = await context.newPage();
		observeMemberPlay(owner, info);
		observeMemberPlay(player, info);
		const [host, guest] = await Promise.all([signUp(owner), signUp(player)]);
		expect(host.did !== guest.did).toBe(true);
		await Promise.all([
			assertMemberPlayAvailable(owner, info, true),
			assertMemberPlayAvailable(player, info, true)
		]);
		const prior = await publicPlay(owner, player, host, guest);
		memberPlayStage(info, 'Verify anonymous discovery and exact public versions');
		const checkRestricted = await publicReads(reader, prior);
		memberPlayStage(info, 'Refuse conversion eligibility to the invited player');

		const refused = await player.request.post(convert, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': guest.did },
			data: { actor: guest.did, world: prior.world, action: 'status' }
		});

		expect(refused.status()).toBe(403);
		expect((await refused.json()).error === 'Forbidden').toBe(true);

		memberPlayStage(
			info,
			'Require separate permission to share membership with current and future players'
		);

		const blocked = () =>
			owner.request.post(convert, {
				headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': host.did },
				data: { actor: host.did, world: prior.world, action: 'status' }
			});

		expect((await blocked()).status()).toBe(409);
		await action(button(player, 'Check roster sharing'), roster, guest.did);
		await expect(
			player.getByText('All current and future members', { exact: false })
		).toBeVisible();
		await action(button(player, 'Allow roster sharing'), roster, guest.did);
		await action(button(player, 'Withdraw permission'), roster, guest.did);
		expect((await blocked()).status()).toBe(409);
		await action(button(player, 'Allow roster sharing'), roster, guest.did);

		memberPlayStage(info, 'Review the permanent change, lose completion and recover by status');
		await loseCompletion(owner, host.did, prior.world, checkRestricted);
		memberPlayStage(info, 'Refuse fresh public lookups while preserving the original PDS record');
		await checkRestricted();

		// An old public invitation receipt must never become a private roster read.
		const stale = await owner.request.post(members, {
			headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': host.did },
			data: prior.invited
		});

		expect(stale.status()).toBe(404);
		expect(stale.headers()['cache-control']).toBe('private, no-store');
		expect((await stale.body()).includes(guest.did)).toBe(false);

		const title = uniqueLabel('t');
		let leaked = false;
		let reads = 0;

		for (const page of [owner, player]) {
			page.on('framenavigated', (frame) => {
				leaked ||= frame.url().includes(title);
			});
			page.on('request', (request) => {
				leaked ||= request.url().includes(title);

				if (request.url() === view) reads++;
			});
		}

		memberPlayStage(info, 'Approve opening and reading a new private scene as the owner');
		await openPrivate(owner, host, prior.world, guest.did, title);
		memberPlayStage(info, 'Read earlier scenes without asking to read a private scene');
		const checkRemoved = await checkHistory(player, guest, prior, reader);
		expect(reads).toBe(1);
		expect((await player.locator('main').textContent())?.includes(title)).toBe(false);
		memberPlayStage(info, 'Remove the player and reject the previous directory and scene choices');
		await button(owner, 'Remove member').click();
		await button(owner, 'Confirm removal').click();
		await expect(owner.getByRole('heading', { name: 'Players · 0' })).toBeVisible({
			timeout: interactionTimeout
		});
		await checkRemoved();

		memberPlayStage(info, 'Keep the private scene out of URLs, browser storage and public repos');
		expect(leaked).toBe(false);

		for (const page of [owner, player]) {
			const saved = await page.evaluate(() =>
				JSON.stringify([
					localStorage,
					sessionStorage,
					history.state,
					document.referrer,
					location.href,
					document.title,
					...Array.from(document.links, (link) => link.href)
				])
			);

			expect(saved.includes(title)).toBe(false);
		}

		await expectNotPublic(reader, prior.world, [host.did, guest.did], [title]);
	} finally {
		await context.close();
	}
});
