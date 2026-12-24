import { expect, test } from '@playwright/test';
import { pds } from './journey-support.js';

test.use({ viewport: { width: 320, height: 640 }, colorScheme: 'dark', reducedMotion: 'reduce' });

// A wide input could push the suffix off a phone, and a visual-only addon
// would leave screen reader users guessing which handle will be registered.
test('signup shows and announces the advertised suffix while editing a short name', async ({
	page
}) => {
	const response = await page.request.get(`${pds}/xrpc/com.atproto.server.describeServer`);
	expect(response.ok()).toBe(true);
	const server: { availableUserDomains: string[] } = await response.json();
	const [domain] = server.availableUserDomains;

	if (!domain) throw new Error('The local PDS must advertise a signup domain.');

	// Refused names return via the query string. Quotes must remain literal text.
	const prior = 'a"><b>ø</b>';
	await page.goto(`${pds}/account/signup?${new URLSearchParams({ name: prior })}`);
	const handle = page.getByLabel('Handle', { exact: true });
	await expect(handle).toHaveValue(prior);
	await handle.fill('a'.repeat(63));
	await expect(handle).toHaveAccessibleDescription(new RegExp(domain.replaceAll('.', '[.]')));
	await expect(page.getByText(domain, { exact: true })).toBeInViewport({ ratio: 1 });
	await page.keyboard.press('Tab');
	await expect(page.getByLabel('Email address')).toBeFocused();
});
