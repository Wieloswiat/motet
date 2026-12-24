import { randomBytes } from 'node:crypto';
import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_admin_createinvite as create,
	at_motet_pilot_admin_listinvites as list,
	at_motet_pilot_admin_revokeinvite as revoke
} from '@motet/lexicons';
import { app, pds, signIn, uniqueLabel, type Account } from './journey-support.js';

// Only the isolated, invite-required PDS may supply the disposable operator.
test.use({ trace: 'off', screenshot: 'off' });

test.setTimeout(180_000);

function operator(): Account {
	const handle = process.env.MOTET_E2E_ADMIN_HANDLE;
	const did = process.env.MOTET_E2E_ADMIN_DID;
	const password = process.env.MOTET_E2E_ADMIN_PASSWORD;

	if (!handle?.endsWith('.pds.motet.test') || !did || !password)
		throw new Error('Missing local operator');

	return { handle, did, password };
}

async function issue(page: Page, count = 1) {
	const uses = page.getByRole('spinbutton', { name: 'Signups per code' });
	await expect(uses).toHaveValue('1');

	if (count > 1) await uses.fill(String(count));
	await page.getByRole('button', { name: 'Create invite' }).click();
	await expect(page.getByRole('status')).toHaveText('Invite created.');

	const entry = page
		.getByRole('listitem')
		.filter({ has: page.getByRole('button', { name: 'Hide', exact: true }) });

	await expect(entry).toContainText(count === 1 ? '1 use left' : `${count} uses left`);
	const code = await entry.locator('code').innerText();
	expect(/^pds-[a-z2-7]{10}$/.test(code)).toBe(true);

	return code;
}

async function redeem(page: Page, inviteCode: string) {
	const label = uniqueLabel('u');
	const handle = `${label}.pds.motet.test`;
	const password = `Test-${randomBytes(16).toString('hex')}`;

	const response = await page.request.post(`${pds}/xrpc/com.atproto.server.createAccount`, {
		data: { handle, password, email: `${label}@example.invalid`, inviteCode }
	});

	return { response, handle, password };
}

async function rejected(page: Page, code: string) {
	const { response } = await redeem(page, code);
	expect(response.status()).toBe(400);
	const body: { error: string } = await response.json();
	expect(body.error).toBe('InvalidInviteCode');
}

// A hidden link would not stop direct requests. Two people might also try
// the final spot on the same code before either sees it marked as spent.
test('only operators can issue signup codes; neither spent nor revoked codes work', async ({
	page,
	browser
}) => {
	test.skip(
		process.env.MOTET_E2E_ADMIN !== 'enabled',
		'Requires an isolated invite-only PDS and operator.'
	);
	await page.goto('/sign-in');
	await signIn(page, operator());
	await page.getByRole('button', { name: 'Account menu' }).click();
	await page.getByRole('link', { name: 'Settings', exact: true }).click();
	await page.getByRole('link', { name: 'Manage invites' }).click();
	await expect(page).toHaveURL(`${app}/settings#invites`);
	const used = await issue(page);
	const { response, handle, password } = await redeem(page, used);
	expect(response.status()).toBe(200);
	const { did }: { did: string } = await response.json();
	await rejected(page, used);
	await page.getByRole('button', { name: 'Refresh' }).click();
	await expect(page.getByRole('listitem').first()).toContainText('Used');

	await page.setViewportSize({ width: 360, height: 800 });
	const shared = await issue(page, 2);
	expect((await redeem(page, shared)).response.status()).toBe(200);
	await page.getByRole('button', { name: 'Refresh' }).click();
	await expect(page.getByRole('listitem').first()).toContainText('1 use left');
	const last = await Promise.all([redeem(page, shared), redeem(page, shared)]);
	expect(last.map(({ response }) => response.status()).sort()).toEqual([200, 400]);
	await rejected(page, shared);

	const unused = await issue(page, 3);
	expect((await redeem(page, unused)).response.status()).toBe(200);
	page.once('dialog', (dialog) => dialog.accept());
	await page.getByRole('button', { name: 'Revoke', exact: true }).click();
	await expect(page.getByRole('status')).toHaveText('Invite revoked.');
	await page.reload();
	await expect(page.getByRole('listitem').first()).toContainText('Revoked');
	await rejected(page, unused);

	await page.goto('/admin');
	await expect(page).toHaveURL(`${app}/settings#invites`);
	await expect(page.getByRole('listitem').first()).toContainText('Revoked');

	const player = await browser.newPage();

	try {
		await player.goto(`${app}/sign-in`);
		await signIn(player, { handle, did, password });
		expect((await player.goto(`${app}/admin`))?.status()).toBe(404);
		await player.goto(`${app}/settings#invites`);
		await expect(player.getByRole('link', { name: 'Manage invites' })).toHaveCount(0);
		await expect(player.getByRole('button', { name: 'Create invite' })).toHaveCount(0);
		const headers = { origin: app, 'X-Motet-Account': did };
		expect(
			(await player.request.get(`${app}/xrpc/${list.ListInvitesNsid}`, { headers })).status()
		).toBe(403);

		for (const [nsid, data] of [
			[create.CreateInviteNsid, { useCount: 2 }],
			[revoke.RevokeInviteNsid, { code: unused }]
		] as const) {
			const refused = await player.request.post(`${app}/xrpc/${nsid}`, { data, headers });
			expect(refused.status()).toBe(403);
		}
	} finally {
		await player.close();
	}
});
