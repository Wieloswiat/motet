import { expect, test, type Page } from '@playwright/test';
import { app, currentSession, interactionTimeout, signIn, signUp } from './journey-support.js';

// A narrow screen hides the menu while a panel is open. Losing the fragment
// on hydration or Back would strand guests on the wrong side of that drill.
test('guests can return from a phone settings bookmark without operator access', async ({
	page
}) => {
	await page.setViewportSize({ width: 360, height: 740 });
	await page.goto('/settings#appearance');
	const reading = page.getByRole('region', { name: 'Reading and appearance' });
	await reading.getByRole('link', { name: 'Settings' }).click();
	const menu = page.getByRole('navigation', { name: 'Settings' });
	await expect(menu).toBeVisible();
	await page.goBack();
	await expect(reading.getByRole('switch', { name: 'Reduce motion' })).toBeVisible();

	await page.goto('/settings#invites');
	await expect(menu).toBeVisible();
	await expect(menu.getByRole('link', { name: 'Manage invites' })).toHaveCount(0);
	await expect(page.getByRole('button', { name: 'Create invite' })).toHaveCount(0);
});

// Some engines include UTC in the IANA list. A duplicate key used to crash
// both the local clock and the account's quiet hours before either could open.
test('readers can choose UTC for their clock and another zone for quiet hours', async ({
	page
}) => {
	test.setTimeout(120_000);
	await signUp(page);
	await page.addInitScript(() => {
		const supported = Intl.supportedValuesOf;
		Intl.supportedValuesOf = (key) => {
			const values = supported(key);

			return key === 'timeZone' && !values.includes('UTC') ? [...values, 'UTC'] : values;
		};
	});
	await page.goto('/settings#time');
	const zones = page.getByRole('combobox', { name: 'Time zone' });
	await zones.selectOption('UTC');
	await page.reload();
	await expect(zones).toHaveValue('UTC');
	await page.getByRole('link', { name: 'Notifications', exact: true }).click();
	await page.getByText('Quiet hours', { exact: true }).click();
	await zones.selectOption('Europe/Warsaw');
	await page.getByRole('button', { name: 'Save quiet hours' }).click();
	await expect(page.getByText('Saved.', { exact: true })).toBeVisible();
	await page.reload();
	await page.getByText('Quiet hours', { exact: true }).click();
	await expect(zones).toHaveValue('Europe/Warsaw');
});

async function openMenu(page: Page) {
	await page.getByRole('button', { name: 'Account menu', exact: true }).click();

	return page.getByRole('dialog', { name: 'Account', exact: true });
}

// A server-wide list would let a second browser see or revoke the first
// browser's accounts. Reloading all tabs on switch would erase unsaved work.
test('switching keeps the editor with its author and sign-out stays in this browser', async ({
	page,
	browser
}) => {
	test.setTimeout(240_000);
	const other = await browser.newContext({ baseURL: app });

	try {
		const second = await other.newPage();
		const alice = await signUp(page);
		const bob = await signUp(second);
		const editor = await page.context().newPage();
		await editor.goto('/characters');
		const name = editor.getByLabel('Name', { exact: true });
		await name.fill('Unpublished character');

		await page.setViewportSize({ width: 360, height: 740 });
		await page.goto('/settings?from=only-alice#account');
		const menu = await openMenu(page);
		await menu.getByRole('link', { name: 'Add account' }).click();
		await signIn(page, bob);
		await expect(page).toHaveURL(`${app}/settings`);
		const lock = editor.getByRole('dialog', { name: 'Check your account' });
		await expect(lock).toBeVisible({ timeout: interactionTimeout });
		await editor.keyboard.press('Escape');
		await editor.keyboard.press('Escape');
		await expect(lock).toBeVisible();

		await openMenu(page);
		await Promise.all([
			page.waitForEvent('load'),
			menu.getByRole('button', { name: `Switch to ${alice.handle}` }).click()
		]);
		await expect(lock).not.toBeVisible({ timeout: interactionTimeout });
		await expect(name).toHaveValue('Unpublished character');
		expect((await currentSession(page)).did).toBe(alice.did);
		await editor.close();

		const isolated = await openMenu(second);
		await expect(isolated.getByRole('link', { name: 'Add account' })).toBeVisible();
		await expect(isolated.getByText(alice.handle, { exact: true })).toHaveCount(0);
		await second.keyboard.press('Escape');
		await openMenu(page);
		await menu.getByRole('link', { name: 'Settings' }).click();
		await page.getByRole('link', { name: 'Account', exact: true }).click();
		const account = page.getByRole('region', { name: 'Account', exact: true });
		await expect(account.getByText(alice.did)).toBeVisible();
		await account.getByRole('button', { name: 'Sign out all accounts in this browser' }).click();
		await expect(page).toHaveURL(`${app}/sign-in`);
		const list = await page.request.get(`${app}/oauth/accounts`);
		expect(await list.json()).toEqual({ accounts: [] });
		expect((await currentSession(second)).did).toBe(bob.did);

		// If the menu cannot load the list, signing out of just one account
		// must not strand the remaining account on a fresh sign-in form.
		await openMenu(second);
		await isolated.getByRole('link', { name: 'Add account' }).click();
		await signIn(second, alice);
		await second.route(`${app}/oauth/accounts`, (route) => route.abort());
		await openMenu(second);
		await expect(isolated.getByRole('status')).toContainText('Could not check other accounts');
		await Promise.all([
			second.waitForEvent('load'),
			isolated.getByRole('button', { name: `Sign out of @${alice.handle}` }).click()
		]);
		await expect(second).toHaveURL(`${app}/`);
		expect((await currentSession(second)).did).toBe(bob.did);
	} finally {
		await other.close();
	}
});
