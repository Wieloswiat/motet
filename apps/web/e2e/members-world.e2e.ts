import { randomBytes, randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_beginworld as publicBegin,
	at_motet_pilot_finishmembersworld as finish,
	at_motet_pilot_finishworld as publicFinish,
	at_motet_pilot_getmembersworldattempt as status,
	at_motet_pilot_getworld as publicLookup,
	at_motet_pilot_reentermembersworld as reenter,
	at_motet_pilot_stagemembersworld as stage
} from '@motet/lexicons';
import {
	app,
	backupSecrets,
	interactionTimeout,
	pds,
	signUp,
	uniqueLabel,
	type Account
} from './journey-support.js';

const lane = process.env.MOTET_E2E_MEMBERS_WORLD_CREATION;
const loseReply = lane === 'fault';
const enabled = lane === 'enabled' || loseReply;
const setup = `${app}/new-world`;
const stagePath = `/xrpc/${stage.StageMembersWorldNsid}`;
const finishPath = `/xrpc/${finish.FinishMembersWorldNsid}`;
const reenterPath = `/xrpc/${reenter.ReenterMembersWorldNsid}`;

const publicMethods = [
	publicBegin.BeginWorldNsid,
	publicFinish.FinishWorldNsid,
	publicLookup.GetWorldNsid
];

async function consent(page: Page, account: Account, approve: boolean): Promise<void> {
	await expect(page).toHaveURL(new RegExp(`^${pds}/oauth/authorize\\?`), {
		timeout: interactionTimeout
	});

	const allow = page.getByRole('button', { name: /^Allow as / });
	const passwordInput = page.getByLabel('Password', { exact: true });
	const selectedAccount = page.getByRole('button', { name: `@${account.handle}` });
	await expect(allow.or(passwordInput).or(selectedAccount).first()).toBeVisible({
		timeout: interactionTimeout
	});

	if (await selectedAccount.isVisible()) {
		await selectedAccount.click();
		await expect(allow.or(passwordInput).first()).toBeVisible({ timeout: interactionTimeout });
	}

	if (await passwordInput.isVisible()) {
		await passwordInput.fill(account.password);
		await page.getByRole('button', { name: 'Continue', exact: true }).click();
	}

	const callback = page.waitForResponse((response) => {
		const url = new URL(response.url());

		return url.origin === app && response.status() === 303 && url.pathname.startsWith('/oauth/');
	});

	await (approve ? allow : page.getByRole('button', { name: 'Deny', exact: true })).click();
	const landing = new URL((await callback).headers().location, app);
	expect(landing.pathname).toBe('/new-world');
	expect([...landing.searchParams.keys()].sort()).toEqual(['consent', 'consentAttempt']);
	expect(landing.searchParams.get('consent')).toBe(approve ? 'granted' : 'denied');
	await expect(page).toHaveURL(setup);
}

async function toDetails(page: Page, account: Account): Promise<void> {
	await page.goto('/new-world');
	const anyone = page.getByRole('radio', { name: 'Anyone' });

	await expect(anyone).toBeChecked();
	await anyone.focus();
	await anyone.press('ArrowRight');
	await expect(page.getByRole('radio', { name: 'World members' })).toBeChecked();
	await page.getByRole('button', { name: 'Continue with World members' }).click();
	await consent(page, account, true);
	await page.getByRole('button', { name: 'Continue with your account' }).click();
	await expect(page.getByRole('heading', { name: 'Name your World' })).toBeVisible();
}

async function toBackup(page: Page, handle: string): Promise<void> {
	await page.getByLabel('World name').fill('Browser World');
	await page.getByLabel('World handle').fill(handle);
	await page.getByRole('button', { name: 'Continue to backup' }).click();
	await expect(page.getByRole('heading', { name: 'Save a recovery backup' })).toBeVisible({
		timeout: interactionTimeout
	});
}

// These tests exercise real backup passphrases and signed submissions.
test.use({ trace: 'off', screenshot: 'off' });

test.describe('controlled members-only World creation', () => {
	test.setTimeout(180_000);

	// A query hint, old AppView, or unsupported account must never enable private setup.
	test('off, unsupported, or unavailable creation keeps the public setup', async ({ page }) => {
		test.skip(enabled, 'This lane checks the public fallback when private setup is unavailable.');

		await signUp(page);
		await page.goto(`/new-world?consentAttempt=${randomUUID()}&consent=granted`);
		await expect(page).toHaveURL(setup);
		await expect(page.getByRole('heading', { name: 'Start a World' })).toBeVisible();
		await expect(page.getByLabel('World name')).toBeVisible();
		await expect(page.getByLabel('World handle')).toBeVisible();
		await expect(page.getByRole('radio', { name: 'World members' })).toHaveCount(0);
		const outage = page.getByText('Members-only setup is unavailable right now.');

		if (lane === 'unavailable') await expect(outage).toBeVisible();
		else await expect(outage).toHaveCount(0);
	});

	// Reload must not regenerate the owner key under the same reservation or take the public path.
	test('mobile reload cannot continue with an unsaved owner key', async ({ page }, testInfo) => {
		test.skip(!enabled, 'Needs the enabled creation backend.');

		await page.setViewportSize({ width: 390, height: 844 });
		const errors: Error[] = [];
		page.on('pageerror', (error) => errors.push(error));
		const account = await signUp(page);
		await toDetails(page, account);
		await toBackup(page, `${uniqueLabel('m')}.motet.test`);
		expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
			390
		);
		await page.screenshot({ path: testInfo.outputPath('mobile-backup.png') });
		await page.reload();
		await expect(
			page.getByRole('heading', { name: 'This draft can’t be continued here' })
		).toBeVisible();
		await expect(page.getByRole('button', { name: 'Finish creating World' })).toHaveCount(0);
		await page.getByRole('button', { name: 'Discard draft and start again' }).click();
		await expect(page.getByRole('radio', { name: 'Anyone' })).toBeChecked();
		expect(errors).toEqual([]);
	});

	// Denial must not publish. A lost tenor response must retry the sealed attempt,
	// and an authenticated creation receipt alone does not grant member access.
	test('backs up locally, finishes, and rechecks member entry', async ({ page }, testInfo) => {
		test.skip(!enabled, 'Needs the enabled creation backend.');

		const requests: { url: string; body: string }[] = [];
		const errors: Error[] = [];
		page.on('pageerror', (error) => errors.push(error));
		page.on('request', (request) =>
			requests.push({ url: request.url(), body: request.postData() ?? '' })
		);

		const account = await signUp(page);
		const handle = `${uniqueLabel('m')}.motet.test`;
		await page.goto(`/new-world?consentAttempt=${randomUUID()}&consent=granted`);
		await expect(page.getByRole('radio', { name: 'Anyone' })).toBeChecked();
		await toDetails(page, account);
		await toBackup(page, handle);
		const passphrase = `owner-backup-${randomBytes(12).toString('hex')}`;
		const wrong = `${passphrase}-wrong`;
		await page.getByLabel('Choose a backup passphrase').fill(passphrase);
		const download = page.waitForEvent('download');
		await page.getByRole('button', { name: 'Download backup' }).click();
		const local = await (await download).path();

		if (local === null) throw new Error('No downloaded backup');

		const json = await readFile(local, 'utf8');
		const { worldDid, didKey }: { worldDid: string; didKey: string } = JSON.parse(json);

		const reserve = requests.find(
			(request) => request.url === `${app}${stagePath}` && request.body.includes('"reserve"')
		);

		const draft = JSON.parse(reserve?.body ?? '').draft;
		expect(draft.rotationKey).toBe(didKey);
		const secrets = backupSecrets(json, passphrase, wrong, worldDid, draft.rotationKey);

		await page.getByLabel('Backup file').setInputFiles(local);
		await page.getByLabel('Backup passphrase', { exact: true }).fill(wrong);
		await page.getByRole('button', { name: 'Verify backup' }).click();
		await expect(page.getByRole('alert')).toHaveText(
			'Could not verify backup. Check the file and passphrase.'
		);
		await expect(page.getByRole('button', { name: 'Ask for approval' })).toHaveCount(0);
		expect(requests.filter(({ body }) => body.includes('"manage"'))).toHaveLength(0);
		await page.getByLabel('Backup passphrase', { exact: true }).fill(passphrase);
		await page.getByRole('button', { name: 'Verify backup' }).click();
		await expect(page.getByRole('heading', { name: 'Your backup is checked' })).toBeFocused();
		await page.screenshot({ path: testInfo.outputPath('desktop-backup-verified.png') });
		await page.getByRole('button', { name: 'Ask for approval', exact: true }).click();
		await consent(page, account, false);
		await expect(page.getByRole('alert')).toContainText('You didn’t approve the request');
		const plc = `https://plc.motet.test/${worldDid}`;
		expect((await page.request.get(plc)).status()).toBe(404);
		expect(requests.filter(({ url }) => url === `${app}${finishPath}`)).toHaveLength(0);

		await page.goto(`/new-world?consentAttempt=${randomUUID()}&consent=granted`);
		await expect(page).toHaveURL(setup);

		const denied = page.waitForResponse((response) => response.url() === `${app}${finishPath}`);

		await page.getByRole('button', { name: 'Finish creating World' }).click();
		expect((await denied).status()).toBe(403);
		await expect(page.getByRole('alert')).toContainText('Approve the request');
		expect((await page.request.get(plc)).status()).toBe(404);

		await page.getByRole('button', { name: 'Ask for approval again' }).click();
		await consent(page, account, true);
		await page.reload();
		await expect(page.getByRole('button', { name: 'Finish creating World' })).toBeVisible();
		expect(requests.filter(({ url }) => url === `${app}${finishPath}`)).toHaveLength(1);

		const firstFinish = page.waitForResponse(
			(response) => response.url() === `${app}${finishPath}`
		);

		await page.getByRole('button', { name: 'Finish creating World' }).click();
		expect((await firstFinish).status()).toBe(loseReply ? 502 : 200);

		if (loseReply) {
			await expect(
				page.getByRole('heading', { name: 'We haven’t confirmed creation' })
			).toBeVisible();
			expect((await page.request.get(plc)).status()).toBe(200);
			await page.reload();
			await page.getByRole('button', { name: 'Retry creation' }).click();
		}

		await expect(page.getByRole('heading', { name: 'World created' })).toBeVisible();
		expect((await page.request.get(plc)).status()).toBe(200);
		await expect(page.getByText(`@${handle}`, { exact: true })).toHaveCount(0);
		expect(requests.filter(({ url }) => url === `${app}${reenterPath}`)).toHaveLength(0);
		await page.getByRole('button', { name: 'Open World' }).click();
		await expect(page.getByText(`@${handle}`, { exact: true })).toBeVisible();
		await expect(page.getByRole('heading', { name: `@${handle}`, exact: true })).toBeFocused();
		await expect(page.getByRole('heading', { name: 'World created', level: 1 })).toBeVisible();
		await expect(page).toHaveTitle('World created');
		await expect(page.getByText('Member access confirmed.', { exact: true })).toBeVisible();
		const home = page.getByRole('link', { name: 'Motet home' });

		await expect(home).toHaveAttribute('href', '/');
		await page.screenshot({ path: testInfo.outputPath('desktop-live-member-entry.png') });
		await page.reload();
		await expect(page.getByRole('button', { name: 'Open World' })).toBeVisible();
		await expect(page.getByText(`@${handle}`, { exact: true })).toHaveCount(0);
		await page.getByRole('button', { name: 'Open World' }).click();
		await expect(page.getByText(`@${handle}`, { exact: true })).toBeVisible();
		await expect(page).toHaveURL(setup);

		const stored = await page.evaluate(() => ({
			session: Object.entries(sessionStorage),
			local: Object.values(localStorage)
		}));

		const attempt = stored.session.find(([key]) => key === 'motet.membersWorldAttempt.v1')?.[1];
		expect(attempt).toMatch(/^[a-f0-9-]{36}$/);
		expect(stored.session.filter(([key]) => key.startsWith('motet.membersWorld'))).toEqual([
			['motet.membersWorldAttempt.v1', attempt]
		]);

		const persisted = JSON.stringify(stored);

		expect(persisted).not.toContain(handle);
		expect(persisted).not.toContain(worldDid);
		expect(persisted).not.toContain(passphrase);

		const finishes = requests.flatMap(({ body, url }) =>
			url === `${app}${finishPath}` ? [body] : []
		);

		expect(finishes).toEqual(Array<string>(loseReply ? 3 : 2).fill(JSON.stringify({ attempt })));
		expect(
			requests.flatMap(({ body, url }) =>
				url === `${app}${reenterPath}` ? [JSON.parse(body)] : []
			)
		).toEqual([{ world: worldDid }, { world: worldDid }]);
		const signedRequests = requests.filter(({ body }) => body.includes('"signedOperation"'));
		expect(signedRequests).toHaveLength(1);
		expect(signedRequests[0].url).toBe(`${app}${stagePath}`);
		const signature: string = JSON.parse(signedRequests[0].body).signedOperation.sig;
		expect(signature).toBeTruthy();
		expect(persisted).not.toContain(signature);

		for (const { body, url } of requests) {
			expect(publicMethods.some((method) => new URL(url).pathname === `/xrpc/${method}`)).toBe(
				false
			);
			expect(url.includes(signature)).toBe(false);

			for (const secret of secrets) {
				expect(Buffer.from(body).includes(secret) || Buffer.from(url).includes(secret)).toBe(false);
			}
		}

		const receipt = await page.request.get(
			`${app}/xrpc/${status.GetMembersWorldAttemptNsid}?attempt=${attempt}`
		);

		expect(receipt.headers()['cache-control']).toContain('no-store');
		expect(await receipt.json()).toMatchObject({
			attempt,
			phase: 'created',
			world: { did: worldDid, handle, sceneRead: 'membersOnly' }
		});
		await home.click();
		await expect(page).toHaveURL(`${app}/`);
		expect(errors).toEqual([]);
	});
});
