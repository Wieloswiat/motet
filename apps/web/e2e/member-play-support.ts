import { randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { expect, type Page } from '@playwright/test';
import { interactionTimeout, pds, uniqueLabel, type Account } from './journey-support.js';
import { consent, toBackup, toDetails } from './members-world-support.js';

const putSpaceRecord = 'com.atproto.space.putRecord';
const tenor = 'https://tenor.motet.test';

export async function createMembersWorld(page: Page, account: Account): Promise<string> {
	await toDetails(page, account);
	await toBackup(page, `${uniqueLabel('m')}.motet.test`);
	const passphrase = `owner-backup-${randomBytes(12).toString('hex')}`;

	await page.getByLabel('Choose a backup passphrase').fill(passphrase);
	const download = page.waitForEvent('download');

	await page.getByRole('button', { name: 'Download backup' }).click();
	const path = await (await download).path();

	if (!path) throw new Error('Backup was not downloaded');

	const { worldDid }: { worldDid: string } = JSON.parse(await readFile(path, 'utf8'));

	await page.getByLabel('Backup file').setInputFiles(path);
	await page.getByLabel('Backup passphrase', { exact: true }).fill(passphrase);
	await page.getByRole('button', { name: 'Verify backup' }).click();
	await page.getByRole('button', { name: 'Ask for approval', exact: true }).click();
	await consent(page, account, true);
	await page.getByRole('button', { name: 'Finish creating World' }).click();
	await expect(page.getByRole('heading', { name: 'World created' })).toBeVisible({
		timeout: interactionTimeout
	});

	return worldDid;
}

export async function addMemberToRoster(
	page: Page,
	owner: Account,
	world: string,
	member: string
): Promise<void> {
	// Use the owner's real PDS service signature and the hosted Space's writer, not a row fixture.
	const session = await page.request.post(`${pds}/xrpc/com.atproto.server.createSession`, {
		data: { identifier: owner.handle, password: owner.password }
	});

	expect(session.status()).toBe(200);
	const { accessJwt }: { accessJwt: string } = await session.json();

	const auth = await page.request.get(`${pds}/xrpc/com.atproto.server.getServiceAuth`, {
		headers: { authorization: `Bearer ${accessJwt}` },
		params: {
			aud: `${world}#motet_tenor`,
			lxm: putSpaceRecord,
			exp: Math.floor(Date.now() / 1000) + 45
		}
	});

	expect(auth.status()).toBe(200);
	const { token }: { token: string } = await auth.json();
	const collection = 'group.opensocial.membership';

	const result = await page.request.post(`${tenor}/xrpc/${putSpaceRecord}`, {
		headers: { authorization: `Bearer ${token}` },
		data: {
			repo: world,
			space: `at:space/${world}/group.opensocial.members/self`,
			collection,
			rkey: member,
			record: {
				$type: collection,
				member,
				roles: ['motet-world-member'],
				createdAt: new Date().toISOString()
			}
		}
	});

	expect(result.status(), 'the real host must admit the signed membership change').toBe(200);
}

export async function reviewScene(page: Page, title: string, cast: string): Promise<void> {
	await page
		.getByRole('button', { name: 'Open a scene', exact: true })
		.click({ timeout: interactionTimeout });
	await page.getByLabel('Scene title').fill(title);
	await page.getByLabel('Cast members (optional)').fill(cast);
	await page.getByRole('button', { name: 'Review scene' }).click();
	await expect(page.getByRole('heading', { name: 'Review your scene' })).toBeFocused({
		timeout: interactionTimeout
	});
}

export async function checkKnownWorld(page: Page, world: string): Promise<void> {
	await page.getByLabel('World DID', { exact: true }).fill(world);
	await page.getByRole('button', { name: 'Check member access', exact: true }).click();
}

export async function approveSceneRead(page: Page, account: Account): Promise<void> {
	await page.getByRole('button', { name: 'View scene', exact: true }).click();
	await expect(page.getByRole('button', { name: 'Allow scene reading' })).toBeVisible();
	await page.getByRole('button', { name: 'Allow scene reading' }).click();
	await consent(page, account, true, '/play/continue', false);
}
