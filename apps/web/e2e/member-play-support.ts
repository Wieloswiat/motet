import { randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { expect, type Page, type TestInfo } from '@playwright/test';
import { app, interactionTimeout, uniqueLabel, type Account } from './journey-support.js';
import { consent, toBackup, toDetails } from './members-world-support.js';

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

export async function joinByInvitation(
	owner: Page,
	player: Page,
	world: string,
	member: string
): Promise<void> {
	await owner.getByRole('button', { name: 'Open World', exact: true }).click();
	await owner.getByRole('button', { name: 'Manage invitations' }).click();
	await owner.getByLabel('Player DID', { exact: true }).fill(member);
	await owner.getByRole('button', { name: 'Invite player', exact: true }).click();
	await expect(owner.getByRole('button', { name: 'Cancel invitation' })).toBeVisible({
		timeout: interactionTimeout
	});
	await player.goto('/play/continue');
	await player.getByLabel('World DID', { exact: true }).fill(world);
	await player.getByRole('button', { name: 'Check invitations' }).click();
	await player.getByRole('button', { name: 'Accept invitation' }).click();
	await expect(player.getByText('You’re a member of this World.', { exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
}

export async function reviewScene(
	page: Page,
	title: string,
	cast: string,
	label?: string
): Promise<void> {
	await page
		.getByRole('button', { name: 'Open a scene', exact: true })
		.click({ timeout: interactionTimeout });
	await page.getByLabel('Scene title').fill(title);

	if (label) await page.getByLabel('Directory label (optional)').fill(label);
	await page.getByLabel('Cast members (optional)').fill(cast);
	await page.getByRole('button', { name: 'Review scene' }).click();
	await expect(page.getByRole('heading', { name: 'Review your scene' })).toBeFocused({
		timeout: interactionTimeout
	});
}

export async function checkKnownWorld(
	page: Page,
	world: string,
	expected: 'consent-required' | 'authorized'
): Promise<void> {
	await page.getByLabel('World DID', { exact: true }).fill(world);

	const [directory] = await Promise.all([
		page.waitForResponse(
			(response) =>
				response.url() === `${app}/xrpc/at.motet.pilot.memberSceneContinuation` &&
				response.request().method() === 'POST' &&
				response.request().postDataJSON().action === 'selectRoster',
			{ timeout: interactionTimeout }
		),
		page.getByRole('button', { name: 'Check member access', exact: true }).click()
	]);

	expect(directory.status(), 'the roster check must reflect the current consent').toBe(
		expected === 'authorized' ? 200 : 403
	);

	if (expected === 'consent-required') {
		const refusal = await directory.json();
		expect(refusal.error === 'ConsentRequired').toBe(true);
	}
}

export async function approveSceneRead(page: Page, account: Account): Promise<void> {
	await page.getByRole('button', { name: 'View scene', exact: true }).click();
	await expect(page.getByRole('button', { name: 'Allow scene reading' })).toBeVisible();
	await page.getByRole('button', { name: 'Allow scene reading' }).click();
	await consent(page, account, true, '/play/continue', false);
}

const statusPath = '/xrpc/at.motet.pilot.getMemberSceneContinuation';

const memberMethods = new Set([
	'at.motet.pilot.membership',
	'at.motet.pilot.memberSceneContinuation',
	'at.motet.pilot.openAndSelectMemberScene',
	'at.motet.pilot.readMemberScene',
	'at.motet.pilot.startMemberSceneConsent',
	'at.motet.pilot.submitMembersPost'
]);

const codes = new Set([
	'AuthRequired',
	'ConsentRequired',
	'ContinuationInUse',
	'InvalidRequest',
	'MethodNotImplemented',
	'NotFound',
	'NotSupported',
	'PrivatePostConflict',
	'PrivatePostInUse',
	'PrivatePostAttemptLimit',
	'Unavailable'
]);

const directories = new Set(['empty', 'sole', 'multiple', 'incomplete']);
const phases = new Set(['opening', 'selected', 'authorizing', 'ready', 'denied', 'retry']);

const actions = new Set([
	'selectRoster',
	'selectLabel',
	'invite',
	'accept',
	'consent',
	'cancel',
	'preparePost',
	'send',
	'status',
	'retry'
]);

export async function assertMemberPlayAvailable(
	page: Page,
	info: TestInfo,
	posting: boolean
): Promise<void> {
	const response = await page.request.get(`${app}${statusPath}`, {
		headers: { origin: app },
		maxRedirects: 0,
		timeout: interactionTimeout
	});

	const value: { error?: string; pending?: unknown; postingAvailable?: boolean } | null =
		await response.json().catch(() => null);

	const code = value?.error && codes.has(value.error) ? ` ${value.error}` : '';

	info.annotations.push({
		type: 'members-wire',
		description: `Authenticated capability: HTTP ${response.status()}${code}${posting && value?.postingAvailable !== true ? ' (posting not available)' : ''}`
	});

	if (
		!response.ok() ||
		response.headers()['cache-control'] !== 'private, no-store' ||
		value?.pending !== null ||
		(posting && value.postingAvailable !== true)
	) {
		throw new Error(
			'The local authenticated AppView does not expose the requested members-play capability.'
		);
	}
}

export function memberPlayStage(info: TestInfo, description: string): void {
	info.annotations.push({ type: 'members-stage', description });
}

export function observeMemberPlay(page: Page, info: TestInfo): void {
	page.on('response', async (response) => {
		const url = new URL(response.url());
		const method = url.pathname.replace(/^\/xrpc\//, '');

		if (url.origin !== app || !memberMethods.has(method)) return;

		const body: { action?: string } | null = response.request().postDataJSON();
		const action = body?.action && actions.has(body.action) ? ` ${body.action}` : '';

		const value: {
			error?: string;
			directory?: string;
			pending?: { status?: string } | null;
		} | null =
			!response.ok() || method === 'at.motet.pilot.memberSceneContinuation'
				? await response.json().catch(() => null)
				: null;

		const code = value?.error && codes.has(value.error) ? ` ${value.error}` : '';

		const directory =
			value?.directory && directories.has(value.directory) ? ` directory=${value.directory}` : '';

		const phase =
			value?.pending?.status && phases.has(value.pending.status)
				? ` phase=${value.pending.status}`
				: '';

		info.annotations.push({
			type: 'members-wire',
			description: `${method}${action}: HTTP ${response.status()}${code}${directory}${phase}`
		});
	});
}
