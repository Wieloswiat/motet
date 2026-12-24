import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { at_motet_pilot_getworld as getWorld } from '@motet/lexicons';
import {
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	openPublicScene,
	projectionTimeout,
	signUp
} from './journey-support.js';

const announcement = {
	title: 'The last ferry',
	body: 'Finish your crossings before the river freezes.'
};

const location = {
	section: 'Locations',
	field: 'Location',
	filter: 'Locations',
	chosen: 'Ferry steps',
	other: 'Beacon hill'
};

const arc = {
	section: 'Story arcs',
	field: 'Arc',
	filter: 'Arcs',
	chosen: 'The crossing',
	other: 'First frost'
};

const places = [location, arc];

async function saveAndWait(page: Page, reader: APIRequestContext, did: string, archived: boolean) {
	await page.getByRole('button', { name: 'Save changes', exact: true }).click();
	await expect(page.getByRole('status').filter({ hasText: 'World saved.' })).toBeVisible({
		timeout: interactionTimeout
	});

	// A successful owner save can precede the public projection used by Play.
	const state = archived ? { archived: true } : {};
	await expect
		.poll(
			async () => {
				const response = await reader.get(`/xrpc/${getWorld.GetWorldNsid}`, {
					params: { actor: did }
				});

				expect(response.status()).toBe(200);

				return response.json();
			},
			{ message: 'Public readers must see the latest board', timeout: projectionTimeout }
		)
		.toMatchObject({
			did,
			config: {
				announcement,
				locations: [{ name: location.other }, { name: location.chosen, ...state }],
				arcs: [{ name: arc.other }, { name: arc.chosen, ...state }]
			}
		});
}

// A dropped filter could open a scene in the wrong place. Removing archived choices
// from the reader as well as the editor would strand the cast's existing scene.
test('archived locations and arcs still lead to the cast’s scene but cannot be assigned again', async ({
	page,
	request
}) => {
	test.setTimeout(180_000);
	const diagnostics = collectBrowserErrors(page);
	const owner = await signUp(page);
	const world = await createWorld(page, undefined, diagnostics);

	const tab = (name: string) =>
		page
			.getByRole('navigation', { name: 'World', exact: true })
			.getByRole('link', { name, exact: true })
			.click();

	const section = (name: string) =>
		page
			.getByRole('navigation', { name: 'Manage', exact: true })
			.getByRole('button', { name, exact: true })
			.click({ timeout: interactionTimeout });

	await tab('Manage');
	await section('Announcement');
	await page.getByLabel('Announcement title').fill(announcement.title);
	await page.getByLabel('Message', { exact: true }).fill(announcement.body);

	for (const place of places) {
		await section(place.section);

		for (const name of [place.other, place.chosen]) {
			await page.getByRole('button', { name: `Add ${place.field.toLowerCase()}` }).click();
			await page.getByLabel(`${place.field} name`).fill(name);
		}
	}

	await saveAndWait(page, request, world.did, false);

	await tab('Play');
	await page.getByRole('button', { name: location.chosen }).click();
	await page.getByRole('button', { name: arc.chosen }).click();
	await openPublicScene(page, world, owner, diagnostics);
	const url = page.url();
	const title = await page.getByRole('heading', { level: 1 }).innerText();
	const scene = page.getByRole('link', { name: `${title} open`, exact: true });
	await tab('Overview');
	await expect(page.getByRole('article', { name: announcement.title })).toContainText(
		announcement.body
	);
	const mine = page.getByRole('region', { name: 'Your scenes' }).locator(scene);
	await expect(mine).toContainText(location.chosen);
	await expect(mine).toContainText(arc.chosen);
	await expect(mine).toContainText('You’re in the cast');

	await tab('Manage');

	for (const place of places) {
		await section(place.section);
		await page.getByRole('button', { name: `Archive ${place.chosen}` }).click();
	}

	await saveAndWait(page, request, world.did, true);

	await page.setViewportSize({ width: 390, height: 844 });
	await tab('Play');
	await page.getByRole('button', { name: /^Closed/ }).click();
	await expect(scene).toHaveCount(0);
	await page.getByRole('button', { name: /^Yours/ }).click();
	await expect(scene).toBeVisible();

	for (const place of places) {
		const filter = page.getByRole('combobox', { name: place.filter, exact: true });
		await filter.selectOption({ label: `${place.other} · 0` });
		await expect(scene).toHaveCount(0);
		await filter.selectOption({ label: `${place.chosen} (archived) · 1` });
		await expect(scene).toBeVisible();
	}

	await expect(scene).toHaveAttribute('href', new URL(url).pathname);
	expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);

	await page.getByRole('link', { name: 'Open scene', exact: true }).click();

	for (const place of places) {
		const choices = page.getByRole('combobox', { name: place.field, exact: true });
		await expect(choices).toHaveValue('');
		await expect(choices.getByRole('option', { name: place.chosen })).toHaveCount(0);
		await choices.selectOption({ label: place.other });
	}

	await page.getByRole('link', { name: 'Back to scenes' }).click();
	await scene.click();
	await expect(page).toHaveURL(url);
	await expect(page.getByRole('heading', { name: title, exact: true })).toBeVisible();
	expect(diagnostics.errors).toEqual([]);
});
