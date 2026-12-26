import { randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import {
	at_motet_pilot_admin_createinvite as createInvite,
	at_motet_pilot_applications as applications,
	at_motet_pilot_character as characterRecord,
	at_motet_pilot_createcharacter as createCharacter,
	at_motet_pilot_getworld as getWorld,
	at_motet_pilot_listworldcharacters as directory,
	at_motet_pilot_openscene as openScene
} from '@motet/lexicons';
import { expectActivity } from './activity-support.js';
import {
	app,
	createWorld,
	interactionTimeout,
	pds,
	post,
	projectionTimeout,
	sceneProjection,
	signIn,
	signUp,
	uniqueLabel,
	type Account,
	type World
} from './journey-support.js';

const tenor = 'https://tenor.motet.test';

// An invite-only PDS needs its disposable operator. An open one lets all three people sign up.
const inviteOnly = process.env.MOTET_E2E_ADMIN === 'enabled';

const question = 'What happened to the ferry?';
const portQuestion = 'Where did you train?';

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

async function signUpGuest(owner: Page, host: Account, player: Page): Promise<Account> {
	if (!inviteOnly) return signUp(player);

	const label = uniqueLabel('u');
	const handle = `${label}.pds.motet.test`;
	const password = `Motet-password-${randomBytes(12).toString('hex')}`;

	const invite = await owner.request.post(`/xrpc/${createInvite.CreateInviteNsid}`, {
		headers: { origin: app, 'sec-fetch-site': 'same-origin', 'X-Motet-Account': host.did },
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
	await withoutDetails('Invited player sign-in', () => signIn(player, account));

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

async function mapToSheet(owner: Page, source: string, label: string) {
	await owner
		.getByRole('combobox', { name: `Copy ${source} to` })
		.selectOption({ label: 'New sheet field' });
	await owner.getByRole('button', { name: source }).click();
	await owner.getByRole('textbox', { name: 'Field label' }).fill(label);
}

async function appointReviewer(
	owner: Page,
	reviewer: Page,
	did: string,
	membersPath: string
): Promise<void> {
	await openSection(owner, 'Members and invitations');
	await owner.getByLabel('Player handle or DID', { exact: true }).fill(did);
	await owner.getByRole('button', { name: 'Invite player' }).click();
	await expect(owner.getByRole('button', { name: 'Cancel invitation' })).toBeVisible({
		timeout: interactionTimeout
	});
	await reviewer.goto(membersPath);
	await reviewer.getByRole('button', { name: 'Accept invitation' }).click();
	await expect(reviewer.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});

	await owner.getByRole('button', { name: 'Refresh membership' }).click();
	await owner.getByRole('button', { name: 'Manage reviewers' }).click();
	await owner.getByRole('combobox', { name: 'Appoint a reviewer' }).selectOption(did);
	await owner.getByRole('button', { name: 'Confirm appointment' }).click();
	await expect(owner.getByRole('button', { name: 'Revoke review access' })).toBeVisible({
		timeout: interactionTimeout
	});

	// Review access doesn't make this player an owner. They enter through Members.
	const nav = reviewer.getByRole('navigation', { name: 'World', exact: true });
	await nav.getByRole('link', { name: 'Manage', exact: true }).click();
	await expect(reviewer.getByRole('alert')).toContainText('Only the owner can manage this World.', {
		timeout: interactionTimeout
	});
	await nav.getByRole('link', { name: 'Members', exact: true }).click();
	await reviewer.getByRole('link', { name: 'Applications', exact: true }).click();
	await expect(reviewer.getByRole('button', { name: 'Review applications' })).toBeVisible({
		timeout: interactionTimeout
	});
}

async function sendApplication(page: Page, audience: 'owner' | 'reviewers'): Promise<void> {
	await page.getByRole('button', { name: 'Review', exact: true }).click();
	const consent = page.getByRole('checkbox', { name: /current reviewers/ });
	await expect(consent).toBeChecked({ checked: false });

	const keep = page.getByRole('checkbox', { name: /Keep a private character draft/ });
	await expect(keep).not.toBeChecked();
	await expect(keep).toHaveAccessibleName(/Character pitch → History/);
	await expect(keep).toHaveAccessibleName(/Where did you train\? → Training port/);

	if (audience === 'reviewers') {
		await consent.check();
		await expect(keep).not.toBeChecked();
		await keep.check();
	}

	await page.getByRole('button', { name: 'Send application' }).click();
	await expect(page.getByRole('heading', { name: 'Awaiting review' })).toBeVisible({
		timeout: interactionTimeout
	});
}

// Hiding a row in the UI is not enough if the browser receives the answers.
async function reviewerAction(
	page: Page,
	name: string,
	status: number,
	withheld: string[]
): Promise<void> {
	const [reply] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${applications.ApplicationsNsid}`, {
			timeout: interactionTimeout
		}),
		page.getByRole('button', { name, exact: true }).click()
	]);

	expect(reply.status(), name).toBe(status);
	const body = await reply.body();

	for (const secret of withheld)
		expect(body.includes(secret), `private text in reviewer response to ${name}`).toBe(false);
}

async function revokeDuringApproval(owner: Page, reviewer: Page, answers: string[]): Promise<void> {
	await reviewer.getByRole('button', { name: 'Approve', exact: true }).click();
	await expect(reviewer.getByRole('button', { name: 'Confirm approval' })).toBeVisible();

	await openSection(owner, 'Members and invitations');
	await owner.getByRole('button', { name: 'Manage reviewers' }).click();
	await owner.getByRole('button', { name: 'Revoke review access' }).click();
	await owner.getByRole('button', { name: 'Confirm revocation' }).click();
	await expect(owner.getByRole('heading', { name: 'Application reviewers · 0' })).toBeVisible({
		timeout: interactionTimeout
	});

	await reviewerAction(reviewer, 'Confirm approval', 403, answers);
	await expect(reviewer.getByRole('alert')).toContainText('can’t access these applications');
	await withoutDetails('Checking for answers after revocation', async () => {
		for (const answer of answers)
			await expect(reviewer.getByText(answer, { exact: true })).toHaveCount(0);
	});
	await reviewer.getByRole('button', { name: 'Refresh applications' }).click();
	await expect(
		reviewer.getByRole('heading', { name: 'You’re a member of this World.' })
	).toBeVisible({
		timeout: interactionTimeout
	});
	await expect(reviewer.getByRole('button', { name: 'Review applications' })).toHaveCount(0);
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

type CardRecord = { uri: string; cid: string; value: characterRecord.Character };

async function singlePublicCard(reader: APIRequestContext, repo: string, withheld: string[]) {
	const response = await reader.get(`${pds}/xrpc/com.atproto.repo.listRecords`, {
		params: { repo, collection: characterRecord.CharacterNsid }
	});

	expect(response.status()).toBe(200);
	const { records }: { records: CardRecord[] } = await response.json();
	const text = JSON.stringify(records);
	expect(
		withheld.some((secret) => text.includes(secret)),
		'private data in public card'
	).toBe(false);
	expect(records.length).toBe(1);
	const [{ uri, cid }] = records;

	return { uri, cid };
}

type Assignment = { scene: string; title: string; entry: directory.Entry };

// A listed character with no posts must still lead to an assigned scene. Adding just
// the player to the cast would let them narrate but leave the sheet with no way in.
async function castListedCharacter(
	owner: Page,
	world: World,
	entry: directory.Entry
): Promise<Assignment> {
	const { name, uri } = entry.card;
	const title = `First crossing ${uniqueLabel('s')}`;
	await owner
		.getByRole('navigation', { name: 'World', exact: true })
		.getByRole('link', { name: 'Overview', exact: true })
		.click();
	await owner.getByRole('link', { name: 'Open scene', exact: true }).click();
	await owner.getByLabel('Scene title').fill(title);
	await owner.getByRole('button', { name: 'World characters', exact: true }).click();
	await owner.getByRole('button', { name }).click();
	await expect(owner.getByRole('group', { name: 'Assigned characters' })).toContainText(name);

	const [created] = await Promise.all([
		owner.waitForResponse(`${app}/xrpc/${openScene.OpenSceneNsid}`, {
			timeout: interactionTimeout
		}),
		owner.getByRole('button', { name: 'Open scene', exact: true }).click()
	]);

	expect(created.status()).toBe(200);
	const { scene }: openScene.OpenSceneOutput = await created.json();
	await expect(owner.getByRole('heading', { name: title })).toBeVisible({
		timeout: projectionTimeout
	});
	const opened = await sceneProjection(owner, world, scene);
	expect(opened.scene.value).toMatchObject({
		cast: expect.arrayContaining([entry.author]),
		characters: [uri]
	});

	return { scene, title, entry };
}

async function playFromSheet(
	owner: Page,
	player: Page,
	world: World,
	{ scene, title, entry }: Assignment
) {
	const { name, uri } = entry.card;
	const playerSheet = player.url();
	await player.getByRole('button', { name: 'Scenes', exact: true }).click();
	await expect(player.getByText('No public appearances yet.')).toBeVisible();
	await player
		.getByRole('region', { name: 'In the cast' })
		.getByRole('link', { name: `Write as ${name} in ${title}` })
		.click({ timeout: interactionTimeout });
	const speaker = player.getByRole('combobox', { name: 'Character', exact: true });
	await expect(speaker).toHaveValue(uri);
	await expect(speaker.getByRole('option', { name: /Narrate/ })).toHaveCount(0);
	const body = 'I cast off the last line.';
	const sent = await post(player, body);
	expect(['admitted', 'pending']).toContain(sent.status);
	await expect
		.poll(async () => (await sceneProjection(owner, world, scene)).posts, {
			timeout: projectionTimeout
		})
		.toMatchObject([
			{
				uri: sent.uri,
				cid: sent.cid,
				author: entry.author,
				characterName: name,
				value: { body, register: 'in-character', character: uri }
			}
		]);
	await owner.reload();
	const article = owner.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
	await expect(article).toContainText(body);
	await article.getByRole('link', { name, exact: true }).click();
	await expect(owner).toHaveURL(playerSheet);
}

// Saving one panel could erase another, a theme change could strand an application under
// review, or approval could record a decision without adding the member. Storing answers
// in either repository would publish them permanently. An appointment alone must neither
// reveal private answers nor authorize a stale decision after revocation.
// A shared review queue must not put an applicant's decisions in the reviewer's Inbox.
test('an applicant shares only a revision with a reviewer and joins after owner approval', async ({
	page: owner,
	browser,
	request
}) => {
	test.setTimeout(180_000);

	const playerContext = await browser.newContext({
		baseURL: app,
		viewport: { width: 390, height: 844 }
	});

	const reviewerContext = await browser.newContext({ baseURL: app });

	try {
		const [player, reviewer] = await Promise.all([
			playerContext.newPage(),
			reviewerContext.newPage()
		]);

		const host = inviteOnly ? await signInOperator(owner) : await signUp(owner);
		const applicant = await signUpGuest(owner, host, player);
		const reviewerAccount = await signUpGuest(owner, host, reviewer);
		const world = await createWorld(owner);
		const membersPath = `/w/${encodeURIComponent(world.did)}/members`;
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
		await owner.getByRole('radio', { name: 'Fantasy', exact: true }).check();
		await saveWorld(owner);

		await openSection(owner, 'Recruiting');
		await owner.getByRole('radio', { name: /^Applications/ }).check();
		await owner.getByRole('textbox', { name: 'Recruiting title' }).fill(title);
		await owner.getByRole('spinbutton', { name: 'Player seats' }).fill('2');
		await owner.getByRole('button', { name: 'Add a field' }).click();
		await owner.getByRole('textbox', { name: 'Question', exact: true }).fill(question);
		await owner.getByRole('button', { name: 'Long text', exact: true }).click();
		await owner.getByRole('switch', { name: 'Required' }).last().click();
		await owner.getByRole('button', { name: 'Add a field' }).click();
		await owner.getByRole('textbox', { name: 'Question', exact: true }).fill(portQuestion);
		await owner.getByRole('switch', { name: 'Required' }).last().click();
		await openSection(owner, 'Character sheet');
		await mapToSheet(owner, 'Character pitch', 'History');
		await mapToSheet(owner, portQuestion, 'Training port');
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
					sheetFields: [
						{ label: 'History', kind: 'long' },
						{ label: 'Training port', kind: 'short', required: true }
					],
					sheetMappings: [{ question: 'pitch' }, { question: expect.any(String) }],
					recruiting: {
						title,
						seats: 2,
						fields: expect.arrayContaining([
							expect.objectContaining({ label: question, kind: 'long', required: true }),
							expect.objectContaining({ label: portQuestion, kind: 'short', required: true })
						])
					}
				}
			});

		await appointReviewer(owner, reviewer, reviewerAccount.did, membersPath);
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
		const pace = 'About once a week';
		const firstPort = `East Quay ${uniqueLabel('e')}`;
		const revisedPort = `West Quay ${uniqueLabel('w')}`;

		const secrets = [
			character,
			pitch,
			firstAnswer,
			revisedAnswer,
			feedback,
			firstPort,
			revisedPort
		];

		const accept = player.getByRole('checkbox', { name: /^I’ve read the World’s rules/ });
		const next = (name: string) => player.getByRole('button', { name, exact: true }).click();
		const answer = player.getByRole('textbox', { name: question, exact: true });
		const port = player.getByRole('textbox', { name: portQuestion, exact: true });
		await player.getByRole('link', { name: 'Apply to join' }).click();
		await expect(player.getByText('1 seat open', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(player.getByText(rules, { exact: true })).toBeVisible();
		await accept.check();
		await player.getByRole('radio', { name: pace }).check();
		await next('Character');
		await player.getByRole('textbox', { name: 'Character name' }).fill(character);
		await next('Story');
		await player.getByRole('textbox', { name: /^Character pitch/ }).fill(pitch);
		await answer.fill(firstAnswer);
		await withoutDetails('Entering the training port', () => port.fill(firstPort));
		await sendApplication(player, 'owner');

		await reviewerAction(reviewer, 'Review applications', 200, [
			applicant.did,
			character,
			pitch,
			firstPort,
			firstAnswer
		]);
		await expect(reviewer.getByText('No applications to review.')).toBeVisible();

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

		// Keep the original application and review tabs open across the decisions.
		const [inbox, reviewerInbox] = await Promise.all([
			playerContext.newPage(),
			reviewerContext.newPage()
		]);

		async function openDecision(label: string) {
			const [link] = await Promise.all([
				expectActivity(inbox, '/inbox', applicant.did, label, secrets),
				expectActivity(reviewerInbox, '/inbox', reviewerAccount.did, null, [
					applicant.did,
					...secrets
				])
			]);

			await expect(link).toContainText(world.name);
			await link.click();
			await expect(inbox).toHaveURL(`${app}/w/${encodeURIComponent(world.did)}/apply`);
		}

		await openDecision('Changes requested');
		await expect(inbox.getByRole('heading', { name: 'Application feedback' })).toBeVisible({
			timeout: interactionTimeout
		});
		const details = inbox.getByRole('region', { name: 'Your application' });
		expect((await details.innerText()).includes(feedback), 'the linked feedback').toBe(true);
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
		await withoutDetails('Revising the training port', () => port.fill(revisedPort));
		await sendApplication(player, 'reviewers');
		await reviewerAction(reviewer, 'Refresh applications', 200, [firstAnswer, firstPort, feedback]);
		await expect(reviewer.getByText(revisedAnswer, { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(reviewer.getByText(applicant.did, { exact: true })).toBeVisible();
		await revokeDuringApproval(owner, reviewer, [revisedAnswer, revisedPort]);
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
		await expect(owner.getByRole('heading', { name: 'Players · 2', exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expect(owner.getByText(applicant.did, { exact: true })).toBeVisible();
		await openDecision('Application accepted');
		await expect(
			inbox.getByRole('heading', { name: 'You’re a member of this World.' })
		).toBeVisible({ timeout: interactionTimeout });
		await player.getByRole('button', { name: 'Refresh status' }).click();
		await expect(
			player.getByRole('heading', { name: 'You’re a member of this World.' })
		).toBeVisible({ timeout: interactionTimeout });
		await player.goto(membersPath);
		await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
			timeout: interactionTimeout
		});
		await expectPrivate(request, world, applicant, secrets);

		// Copy only mapped answers from the accepted revision. Publishing the draft unchanged
		// on approval, or copying by position, could expose private text in a public repo.
		const directoryPath = `/w/${encodeURIComponent(world.did)}/characters`;
		const publicName = `Kestrel ${uniqueLabel('k')}`;
		const history = 'Pilots a ferry on the eastern route.';
		const publicPort = 'North Harbour';

		async function listings() {
			const response = await request.get(`/xrpc/${directory.ListWorldCharactersNsid}`, {
				params: { world: world.did, author: applicant.did }
			});

			expect(response.status()).toBe(200);
			const result: directory.ListWorldCharactersOutput = await response.json();

			const listing = JSON.stringify(result);
			expect(
				secrets.some((secret) => listing.includes(secret)),
				'private answer in the directory'
			).toBe(false);

			return result.characters;
		}

		async function reviewDraft(tab: Page) {
			await tab.getByRole('button', { name: 'Review character draft' }).click();
			const name = tab.getByRole('textbox', { name: 'Name', exact: true });
			const story = tab.getByRole('textbox', { name: /^History/ });
			const training = tab.getByRole('textbox', { name: 'Training port', exact: true });
			await expect(training).toHaveValue(revisedPort);
			await expect(name).toHaveValue(character);
			await expect(story).toHaveValue(pitch);
			await expect(tab.getByRole('textbox', { name: /Summary/ })).toHaveValue('');
			await expect(tab.getByRole('textbox', { name: question })).toHaveCount(0);
			await name.fill(publicName);
			await story.fill(history);
			await training.fill(publicPort);
			await tab.getByRole('button', { name: 'Review character', exact: true }).click();
			await expect(tab.getByText(history, { exact: true })).toBeVisible();
			const stored = await tab.evaluate(() => JSON.stringify([localStorage, sessionStorage]));
			expect(secrets.some((secret) => stored.includes(secret))).toBe(false);
		}

		// If only the first tab remembers the key, losing its receipt can leave a second,
		// unlisted card in the repo. Check the host, not just the World directory.
		const publishUrl = `${app}/xrpc/${createCharacter.CreateCharacterNsid}`;
		const reservations: applications.ApplicationsInput[] = [];
		let attempts = 0;
		playerContext.on('request', (req) => {
			if (req.method() !== 'POST') return;

			if (req.url() === publishUrl) attempts++;

			if (req.url() !== `${app}/xrpc/${applications.ApplicationsNsid}`) return;
			const input: applications.ApplicationsInput = req.postDataJSON();

			if (input.action === 'reserveCharacter') reservations.push(input);
		});

		expect(await listings()).toHaveLength(0);
		await withoutDetails('Reviewing the accepted draft', () => reviewDraft(inbox));
		expect(reservations.length).toBe(0);
		expect(attempts).toBe(0);
		await inbox.route(
			publishUrl,
			async (route) => {
				const response = await route.fetch();
				expect(response.status(), 'publication must succeed before losing its reply').toBe(200);
				await route.abort();
			},
			{ times: 1 }
		);
		await inbox.getByRole('button', { name: 'Publish character' }).click();
		await expect(inbox.getByRole('alert')).toContainText('Publication was not confirmed', {
			timeout: interactionTimeout
		});
		const [reservation] = reservations;

		if (!reservation?.version || !reservation.op) throw new Error('Missing draft reservation');
		const withheld = [...secrets, pace, reservation.version];

		const card = await singlePublicCard(request, applicant.did, withheld);
		expect(card.uri).toBe(
			`at://${applicant.did}/${characterRecord.CharacterNsid}/${reservation.op}`
		);
		const draftUrl = inbox.url();
		await inbox.close();
		const retry = await playerContext.newPage();
		await retry.goto(draftUrl);
		await withoutDetails('Reviewing the draft in a fresh tab', () => reviewDraft(retry));
		await expect(retry.getByText('Publication already started for this draft.')).toBeVisible();
		expect(attempts, 'reopening a draft must not retry publication').toBe(1);
		await retry.getByRole('button', { name: 'Publish character' }).click();
		await expect(
			retry.getByRole('heading', { name: publicName, exact: true, level: 1 })
		).toBeVisible({
			timeout: interactionTimeout
		});
		expect(attempts).toBe(2);
		expect(await singlePublicCard(request, applicant.did, withheld)).toEqual(card);
		await expect.poll(listings, { timeout: projectionTimeout }).toMatchObject([
			{
				author: applicant.did,
				posts: 0,
				sceneCount: 0,
				listingCid: expect.any(String),
				card: {
					...card,
					name: publicName,
					sheet: {
						fields: [{ label: 'History' }, { label: 'Training port' }],
						answers: [{ value: [history] }, { value: [publicPort] }]
					}
				}
			}
		]);
		await expectPrivate(request, world, applicant, secrets);
		const [entry] = await listings();
		const assignment = await castListedCharacter(owner, world, entry);
		await player.goto(directoryPath);
		await player.getByRole('link', { name: new RegExp(publicName) }).click();
		await next('Biography');
		await expect(player.getByText(history, { exact: true })).toBeVisible();
		await expect(player.getByText(publicPort, { exact: true })).toBeVisible();
		await playFromSheet(owner, player, world, assignment);
		await expect(owner.getByText(history, { exact: true })).toBeVisible();
		await player.goto(`/w/${encodeURIComponent(world.did)}/apply`);
		await expect(
			player.getByRole('heading', { name: 'You’re a member of this World.' })
		).toBeVisible({ timeout: interactionTimeout });
		await expect(player.getByRole('button', { name: 'Review character draft' })).toHaveCount(0);
	} finally {
		await Promise.all([playerContext.close(), reviewerContext.close()]);
	}
});
