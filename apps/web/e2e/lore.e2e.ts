import { expect, test, type Page } from '@playwright/test';
import { at_motet_pilot_editlore as edit, at_motet_pilot_getlore as read } from '@motet/lexicons';
import {
	app,
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	projectionTimeout,
	signUp
} from './journey-support.js';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

async function publish(page: Page, world: string, title: string, action = 'Publish publicly') {
	const [response] = await Promise.all([
		page.waitForResponse(`${app}/xrpc/${edit.EditLoreNsid}`, { timeout: interactionTimeout }),
		page.getByRole('button', { name: action, exact: true }).click()
	]);

	expect(response.status()).toBe(200);
	const { page: key, cid }: edit.EditLoreOutput = await response.json();

	if (!key || !cid) throw new Error('Missing published page revision');

	// The reader follows Tap. An older revision at the same address isn't enough.
	await expect
		.poll(
			async () => {
				const tree = await page.request.get(`/xrpc/${read.GetLoreNsid}`, { params: { world } });
				expect(tree.status()).toBe(200);
				const { pages }: read.GetLoreOutput = await tree.json();

				return pages.find((item) => item.page === key)?.cid;
			},
			{ timeout: projectionTimeout }
		)
		.toBe(cid);
	await page.getByRole('link', { name: 'Open page', exact: true }).click();
	await expect(page.getByRole('heading', { name: title, exact: true, level: 1 })).toBeVisible();

	return cid;
}

// A reader using every past mention would still expose the hidden destination.
// A section link that drops the revision would land in the spoiler instead.
test('a lore backlink follows a visible subpage link, disappears inside a spoiler and returns on restore', async ({
	page
}) => {
	test.setTimeout(180_000);
	const diagnostics = collectBrowserErrors(page);
	await signUp(page);
	const world = await createWorld(page, undefined, diagnostics);
	await page
		.getByRole('navigation', { name: 'World', exact: true })
		.getByRole('link', { name: 'Lore' })
		.click();
	await page.getByRole('link', { name: 'New page' }).click();
	const parent = 'Lantern Quay';
	const child = 'Signal tower';
	const revised = 'The keeper’s oath';
	const title = page.getByRole('textbox', { name: 'Title', exact: true });
	const text = page.getByRole('textbox', { name: 'Page text' });
	await title.fill(parent);
	await text.fill('The last ferry leaves at dusk.');
	await publish(page, world.did, parent);

	await page.setViewportSize({ width: 390, height: 844 });
	await page.getByRole('link', { name: 'New subpage' }).click();
	await title.fill(child);
	await text.fill('Night watch');
	await page.getByRole('button', { name: 'Heading', exact: true }).click();
	await text.press('Control+End');
	await page.keyboard.insertText('\nWatch for a light from ');
	await page.getByRole('button', { name: 'Insert link' }).click();
	await page.getByRole('combobox', { name: 'Search lore' }).fill('Quay');
	await page.getByRole('listbox', { name: 'Lore' }).getByRole('option', { name: parent }).click();
	await page.getByRole('button', { name: 'Preview', exact: true }).click();
	const preview = page.getByRole('region', { name: 'Page preview' });
	await expect(preview.getByRole('link', { name: parent })).toBeVisible();
	const original = await publish(page, world.did, child);
	const article = page.getByRole('article');
	const reference = article.getByRole('paragraph').getByRole('link', { name: parent });
	const mentions = article.getByRole('region', { name: 'Mentioned in' });
	const backlink = mentions.getByRole('link', { name: child });
	await reference.click();
	await expect(article.getByText('The last ferry leaves at dusk.')).toBeVisible();
	await backlink.click();
	await expect(article.getByRole('heading', { name: child, exact: true })).toBeVisible();

	await article.getByRole('button', { name: 'Edit page' }).click();
	await title.fill(revised);
	await text.selectText();
	await page.getByRole('button', { name: 'Spoiler' }).click();
	await publish(page, world.did, revised);
	await expect(article.getByRole('region', { name: 'Related pages' })).toHaveCount(0);
	await expect(article.getByText('Watch for a light from')).toBeHidden();
	await article.getByText('Spoiler', { exact: true }).click();
	await article.getByRole('group').getByRole('link', { name: parent }).click();
	const subpages = article.getByRole('region', { name: 'Subpages' });
	const subpage = subpages.getByRole('link', { name: revised });
	await expect(subpage).toBeVisible();
	await expect(mentions).toHaveCount(0);
	await subpage.click();
	await expect(article.getByRole('heading', { name: revised, exact: true })).toBeVisible();

	await article.getByRole('button', { name: 'History' }).click();
	await article.getByRole('list', { name: 'History' }).getByRole('link', { name: child }).click();
	await page
		.getByRole('navigation', { name: 'On this page' })
		.getByRole('link', { name: 'Night watch' })
		.click();

	const section = article
		.getByRole('heading', { name: 'Night watch' })
		.and(page.locator(':target'));

	await expect(section).toBeInViewport();
	await page.reload();
	expect(new URL(page.url()).searchParams.get('version')).toBe(original);
	await expect(section).toBeInViewport();
	await article.getByRole('button', { name: 'Restore revision' }).click();
	await publish(page, world.did, child, 'Restore publicly');
	await reference.click();
	await expect(backlink).toBeVisible();
	expect(diagnostics.errors).toEqual([]);
});
