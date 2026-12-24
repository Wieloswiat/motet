import { randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import {
	at_motet_pilot_admin_createinvite as createInvite,
	at_motet_pilot_applications as applications,
	at_motet_pilot_getworld as getWorld
} from '@motet/lexicons';
import {
	app,
	createWorld,
	interactionTimeout,
	pds,
	projectionTimeout,
	signIn,
	signUp,
	uniqueLabel,
	type Account,
	type World
} from './journey-support.js';

const tenor = 'https://tenor.motet.test';

// An invite-only PDS needs its disposable operator. An open one lets both people sign up.
const inviteOnly = process.env.MOTET_E2E_ADMIN === 'enabled';

const question = 'What should only the owner know';

// Artifacts could keep the operator's password, an invite code or an applicant's answers.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

// Playwright's call log repeats the text it typed. Report the stage, not the credentials.
async function withoutDetails<T>(stage: string, run: () => Promise<T>): Promise<T> {
	try {
		return await run();
	} catch {
		throw new Error(`${stage} failed. Details withheld.`);
	}
}

async function signInOperator(page: Page): Promise<Account> {
	const handle = process.env.MOTET_E2E_ADMIN_HANDLE;
	const did = process.env.MOTET_E2E_ADMIN_DID;
	const password = process.env.MOTET_E2E_ADMIN_PASSWORD;

	if (!handle?.endsWith('.pds.motet.test') || !did || !password)
		throw new Error('Missing local operator');
	const account = { handle, did, password };
	await page.goto('/sign-in');
	await withoutDetails('Operator sign-in', () => signIn(page, account));

	return account;
}

async function redeemInvite(owner: Page, operator: Account, player: Page): Promise<Account> {
	const label = uniqueLabel('u');
	const handle = `${label}.pds.motet.test`;
	const password = `Motet-password-${randomBytes(12).toString('hex')}`;

	const invite = await owner.request.post(`/xrpc/${createInvite.CreateInviteNsid}`, {
		headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': operator.did },
		data: { useCount: 1 }
	});

	expect(invite.status(), 'the operator must be able to issue a signup code').toBe(200);
	const { code }: createInvite.CreateInviteOutput = await invite.json();

	// Create the account directly at the PDS. This journey does not cover its invited signup page.
	const created = await player.request.post(`${pds}/xrpc/com.atproto.server.createAccount`, {
		data: { handle, password, email: `${label}@example.invalid`, inviteCode: code }
	});

	expect(created.status(), 'the PDS must accept an unused signup code').toBe(200);
	const { did }: { did: string } = await created.json();
	const account = { handle, did, password };
	await player.goto('/sign-in');
	await withoutDetails('Applicant sign-in', () => signIn(player, account));

	return account;
}

async function expectAccountMenu(page: Page, account: Account): Promise<void> {
	await page.getByRole('button', { name: 'Account menu' }).click();
	const menu = page.getByRole('dialog', { name: 'Account', exact: true });
	await expect(menu.getByText(account.handle, { exact: true })).toBeInViewport();
	await expect(menu.getByRole('link', { name: 'Add account' })).toBeInViewport();
	await page.keyboard.press('Escape');
	await expect(menu).toBeHidden();
}

async function openSection(page: Page, name: string): Promise<void> {
	await page
		.getByRole('navigation', { name: 'Manage', exact: true })
		.getByRole('button', { name, exact: true })
		.click({ timeout: interactionTimeout });
}

async function saveWorld(page: Page): Promise<void> {
	await page.getByRole('button', { name: 'Save changes' }).click();
	await expect(
		page.getByText('World saved. Public pages may take a moment to update.', { exact: true })
	).toBeVisible({ timeout: interactionTimeout });
}

async function sendApplication(page: Page): Promise<void> {
	await page.getByRole('button', { name: 'Review', exact: true }).click();
	await page.getByRole('button', { name: 'Send application' }).click();
	await expect(page.getByRole('heading', { name: 'Awaiting review' })).toBeVisible({
		timeout: interactionTimeout
	});
}

// Report where an answer appeared, never the page or repository that contained it.
async function expectPrivate(
	reader: APIRequestContext,
	world: World,
	applicant: Account,
	secrets: string[]
): Promise<void> {
	const did = encodeURIComponent(world.did);

	// The question is public in the World's own pages and repository, so its presence shows
	// that these reads would also have found an answer.
	const reads = [
		{ url: `${app}/xrpc/${getWorld.GetWorldNsid}?actor=${did}`, asks: true },
		{ url: `${app}/w/${did}/apply`, asks: true },
		{ url: `${tenor}/xrpc/com.atproto.sync.getRepo?did=${did}`, asks: true },
		{
			url: `${pds}/xrpc/com.atproto.sync.getRepo?did=${encodeURIComponent(applicant.did)}`,
			asks: false
		}
	];

	for (const { url, asks } of reads) {
		const { origin, pathname } = new URL(url);
		const response = await reader.get(url);
		expect(response.status(), `${origin}${pathname} must be public`).toBe(200);
		const body = await response.body();
		expect(body.includes(question), `the question at ${origin}${pathname}`).toBe(asks);

		for (const secret of secrets)
			expect(body.includes(secret), `private text at ${origin}${pathname}`).toBe(false);
	}

	const anonymous = await reader.post(`/xrpc/${applications.ApplicationsNsid}`, {
		headers: { origin: app, 'sec-fetch-site': 'same-origin' },
		data: { world: world.did, actor: applicant.did, action: 'status' }
	});

	expect(anonymous.status(), 'reading an application needs its own account').toBe(401);
}

// Saving one panel could erase another, a theme change could strand an application under
// review, or approval could record a decision without adding the member. Storing answers
// in either repository would publish them permanently.
test('an applicant finds a World, revises a private application and becomes a member', async ({
	page: owner,
	browser,
	request
}) => {
	test.setTimeout(180_000);

	const playerContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	try {
		const player = await playerContext.newPage();
		const host = inviteOnly ? await signInOperator(owner) : await signUp(owner);
		const applicant = inviteOnly ? await redeemInvite(owner, host, player) : await signUp(player);
		const world = await createWorld(owner);
		const description = `A harbour town at first thaw. ${uniqueLabel('d')}`;
		const rules = `Write only your own character. ${uniqueLabel('r')}`;
		const title = `Looking for sailors ${uniqueLabel('t')}`;

		await owner
			.getByRole('navigation', { name: 'World', exact: true })
			.getByRole('link', { name: 'Manage', exact: true })
			.click();
		await openSection(owner, 'About and rules');
		await owner.getByRole('textbox', { name: 'About', exact: true }).fill(description);
		await owner.getByRole('textbox', { name: 'Table rules' }).fill(rules);
		await openSection(owner, 'Theme');
		await owner.getByRole('radio', { name: /^Court/ }).check();
		await saveWorld(owner);

		await openSection(owner, 'Recruiting');
		await owner.getByRole('radio', { name: /^Applications/ }).check();
		await owner.getByRole('textbox', { name: 'Recruiting title' }).fill(title);
		await owner.getByRole('spinbutton', { name: 'Player seats' }).fill('1');
		await owner.getByRole('button', { name: 'Add a field' }).click();
		await owner.getByRole('textbox', { name: 'Question', exact: true }).fill(question);
		await owner.getByRole('button', { name: 'Long text', exact: true }).click();
		await owner.getByRole('switch', { name: 'Required' }).last().click();
		await saveWorld(owner);
		await expectAccountMenu(owner, host);

		await expect
			.poll(
				async () => {
					const response = await request.get(`/xrpc/${getWorld.GetWorldNsid}`, {
						params: { actor: world.did }
					});

					expect(response.status()).toBe(200);

					return response.json();
				},
				{ message: 'both saves must reach public readers', timeout: projectionTimeout }
			)
			.toMatchObject({
				did: world.did,
				displayName: world.name,
				description,
				joinPolicy: 'approval',
				config: {
					rules,
					theme: { preset: 'vellum' },
					recruiting: {
						title,
						seats: 1,
						fields: expect.arrayContaining([
							expect.objectContaining({ label: question, kind: 'long', required: true })
						])
					}
				}
			});

		await player.goto('/');
		const search = player.getByRole('searchbox', { name: 'Search Worlds' });
		await search.click();
		await search.fill(world.name);
		await search.press('Enter');
		await player
			.getByRole('region', { name: 'Worlds', exact: true })
			.getByRole('link')
			.filter({ hasText: world.handle })
			.click();
		await expect(player.getByRole('heading', { name: world.name, exact: true })).toBeVisible();
		await expect(player.getByText(description, { exact: true })).toBeVisible();
		await expect(player.getByRole('heading', { name: 'About', exact: true })).toHaveCSS(
			'font-family',
			/Cormorant Garamond/
		);
		await expectAccountMenu(player, applicant);

		const character = `Tamsin ${uniqueLabel('c')}`;
		const pitch = `A ferry pilot who lost her licence. ${uniqueLabel('p')}`;
		const firstAnswer = `She sank the ferry. ${uniqueLabel('a')}`;
		const revisedAnswer = `Her brother sank the ferry. ${uniqueLabel('b')}`;
		const feedback = `Who else was aboard? ${uniqueLabel('n')}`;
		const secrets = [character, pitch, firstAnswer, revisedAnswer, feedback];

		const accept = player.getByRole('checkbox', { name: /^I’ve read the World’s rules/ });
		const next = (name: string) => player.getByRole('button', { name, exact: true }).click();
		const answer = player.getByRole('textbox', { name: question, exact: true });
		await player.getByRole('link', { name: 'Apply to join' }).click();
		await expect(player.getByText('1 seat open', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(player.getByText(rules, { exact: true })).toBeVisible();
		await accept.check();
		await player.getByRole('radio', { name: 'About once a week' }).check();
		await next('Character');
		await player.getByRole('textbox', { name: 'Character name' }).fill(character);
		await next('Story');
		await player.getByRole('textbox', { name: /^Character pitch/ }).fill(pitch);
		await answer.fill(firstAnswer);
		await sendApplication(player);

		await openSection(owner, 'Applications');
		await expect(owner.getByText(firstAnswer, { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(owner.getByText(applicant.did, { exact: true })).toBeVisible();
		await owner.getByRole('button', { name: 'Ask for changes' }).click();
		await owner.getByRole('textbox', { name: 'What should change?' }).fill(feedback);
		await owner.getByRole('button', { name: 'Send request' }).click();
		await expect(owner.getByText('Changes requested.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		await player.getByRole('button', { name: 'Refresh status' }).click();
		await expect(player.getByRole('heading', { name: 'Changes requested' })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(player.getByText(feedback, { exact: true })).toBeVisible();
		await player.getByRole('button', { name: 'Edit application' }).click();
		await accept.check();
		await next('Character');
		await expect(player.getByRole('textbox', { name: 'Character name' })).toHaveValue(character);
		await next('Story');
		await expect(answer).toHaveValue(firstAnswer);
		await answer.fill(revisedAnswer);
		await sendApplication(player);
		await expectPrivate(request, world, applicant, secrets);

		// The applicant agreed to the rules and questions, not to the World's appearance.
		await openSection(owner, 'Theme');
		await owner.getByRole('combobox', { name: 'Density' }).selectOption('compact');
		await saveWorld(owner);
		await openSection(owner, 'Applications');
		await expect(owner.getByText(revisedAnswer, { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(owner.getByText(firstAnswer, { exact: true })).toHaveCount(0);
		await owner.getByRole('button', { name: 'Approve', exact: true }).click();
		await owner.getByRole('button', { name: 'Confirm approval' }).click();
		await expect(owner.getByText('Player admitted.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});

		await openSection(owner, 'Members and invitations');
		await expect(owner.getByRole('heading', { name: 'Players · 1', exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(owner.getByText(applicant.did, { exact: true })).toBeVisible();
		await player.getByRole('button', { name: 'Refresh status' }).click();
		await expect(
			player.getByRole('heading', { name: 'You’re a member of this World.' })
		).toBeVisible({ timeout: interactionTimeout });
		await player.goto(`/w/${encodeURIComponent(world.did)}/members`);
		await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expectPrivate(request, world, applicant, secrets);
	} finally {
		await playerContext.close();
	}
});
