import { expect, type Page } from '@playwright/test';
import { app, interactionTimeout, pds, type Account } from './journey-support.js';

export async function consent(
	page: Page,
	account: Account,
	approve: boolean,
	destination: '/new-world' | '/play/continue' = '/new-world',
	attemptInReturn = true
): Promise<void> {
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
	expect(landing.pathname).toBe(destination);
	expect([...landing.searchParams.keys()].sort()).toEqual(
		attemptInReturn ? ['consent', 'consentAttempt'] : ['consent']
	);
	expect(landing.searchParams.get('consent')).toBe(approve ? 'granted' : 'denied');
	await expect(page).toHaveURL(`${app}${destination}`);
}

export async function toDetails(page: Page, account: Account): Promise<void> {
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

export async function toBackup(page: Page, handle: string): Promise<void> {
	await page.getByLabel('World name').fill('Browser World');
	await page.getByLabel('World handle').fill(handle);
	await page.getByRole('button', { name: 'Continue to backup' }).click();
	await expect(page.getByRole('heading', { name: 'Save a recovery backup' })).toBeVisible({
		timeout: interactionTimeout
	});
}
