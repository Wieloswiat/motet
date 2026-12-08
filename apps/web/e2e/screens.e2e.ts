import { randomBytes } from 'node:crypto';
import { expect, test } from '@playwright/test';

// The demo screens' paths, from the design page's list. They render demo data
// only, so these tests check loading and theming, not any World workflow.
const screens = [
	'/design/shelves',
	'/board',
	'/inbox',
	'/search',
	'/settings',
	'/profile/aurelia.bsky.social',
	'/profile/iga.bsky.social',
	'/w/gilded-reach/visitor',
	'/w/gilded-reach/apply',
	'/w/gilded-reach/characters',
	'/w/gilded-reach/characters/lady-maren',
	'/w/gilded-reach/lore',
	'/w/gilded-reach/members',
	'/w/gilded-reach/settings',
	'/w/gilded-reach/manage'
];

for (const path of screens) {
	// The engine and demo are classic scripts loaded through Vite. A CSP
	// that blocks them, a missing asset or a hydration error shows up here.
	test(`${path} loads under the production content security policy without errors`, async ({
		page
	}) => {
		const errors: string[] = [];

		page.on('console', (message) => {
			if (message.type() === 'error') {
				errors.push(message.text());
			}
		});
		page.on('pageerror', (error) => {
			errors.push(error.message);
		});

		const response = await page.goto(path, { waitUntil: 'networkidle' });

		expect(response?.status()).toBe(200);
		await expect(page.getByRole('heading').first()).toBeVisible();
		expect(errors).toEqual([]);
	});
}

test('a gallery World paints its own art once the engine mounts it', async ({ page }) => {
	await page.goto('/w/gilded-reach/characters');

	// The art is painted on the root's ::before. Without the engine, or with
	// Motet's own record in its place, the page has no art at all.
	const root = page.locator('.m-world__root').first();

	await expect
		.poll(() => root.evaluate((element) => getComputedStyle(element, '::before').backgroundImage))
		.toMatch(/^url\("data:image\/svg\+xml/);
});

test('the root home page exposes real navigation without sample World shelves', async ({
	page
}) => {
	const errors: string[] = [];

	page.on('console', (message) => {
		if (message.type() === 'error') errors.push(message.text());
	});
	page.on('pageerror', (error) => errors.push(error.message));

	const response = await page.goto('/', { waitUntil: 'networkidle' });
	expect(response?.status()).toBe(200);
	await expect(page.getByRole('heading', { name: 'Recent Worlds', level: 1 })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Start a World', exact: true })).toHaveAttribute(
		'href',
		'/new-world'
	);
	const account = page.getByRole('navigation', { name: 'Account' });
	await expect(account.getByRole('link', { name: 'Sign in', exact: true })).toHaveAttribute(
		'href',
		'/sign-in'
	);
	await page.getByRole('button', { name: 'Find a World', exact: true }).click();
	await expect(page.getByRole('button', { name: 'Open World', exact: true })).toBeVisible();
	await expect(page.locator('a[href^="/design"]')).toHaveCount(0);
	await expect(page.getByText('The Gilded Reach')).toHaveCount(0);
	expect(errors).toEqual([]);
});

// A missing font or disabled ligatures leaves the icon name on the button as text.
test('the sign-in Continue button renders a Material Symbols ligature', async ({ page }) => {
	await page.goto('/sign-in');

	const arrow = page
		.getByRole('button', { name: 'Continue', exact: true })
		.locator('[aria-hidden="true"]');

	await expect(arrow).toBeVisible();

	const advanceInEm = await arrow.evaluate(async (element) => {
		await document.fonts.ready;

		const size = Number.parseFloat(getComputedStyle(element).fontSize);
		const range = document.createRange();

		range.selectNodeContents(element);

		// The text run reveals fallback letters even in a fixed-width icon box.
		return range.getBoundingClientRect().width / size;
	});

	expect(advanceInEm, 'the arrow name must render as one em-wide glyph').toBeCloseTo(1, 1);
});

test('the site header takes a reader home from World setup', async ({ page }) => {
	await page.goto('/new-world');
	await page.getByRole('banner').getByRole('link', { name: 'Motet home' }).click();
	await expect(page.getByRole('heading', { name: 'Recent Worlds', exact: true })).toBeVisible();
});

test('an unknown World is a 404, not an empty screen', async ({ page }) => {
	const handle = `unknown-${randomBytes(8).toString('hex')}.motet.test`;
	const response = await page.goto(`/w/${handle}`);

	expect(response?.status()).toBe(404);
});
