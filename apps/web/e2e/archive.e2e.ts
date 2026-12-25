import { expect, test, type Page } from '@playwright/test';
import {
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	openPublicScene,
	post,
	projectionTimeout,
	sceneProjection,
	signUp,
	uniqueLabel
} from './journey-support.js';

function articles(page: Page) {
	return page.getByRole('region', { name: 'Admitted posts' }).getByRole('article');
}

// Closing scenes instead of pausing the World would strand the cast on reopen.
// A stale public projection could still offer the owner a composer or a new scene.
test('a World can be archived, reopened in the same scene and then deleted for every reader', async ({
	page,
	browser
}) => {
	test.setTimeout(180_000);
	const diagnostics = collectBrowserErrors(page);
	const owner = await signUp(page);
	const world = await createWorld(page, undefined, diagnostics);
	const scene = await openPublicScene(page, world, owner, diagnostics);
	const sceneUrl = page.url();
	const title = await page.getByRole('heading', { level: 1 }).innerText();
	const sceneLink = page.getByRole('list', { name: 'Scenes' }).getByRole('link', { name: title });
	const open = page.getByRole('link', { name: 'Open scene', exact: true });

	const tab = (name: string) =>
		page
			.getByRole('navigation', { name: 'World', exact: true })
			.getByRole('link', { name, exact: true })
			.click();

	async function change(action: 'Archive' | 'Reopen') {
		await tab('Manage');
		await page.getByRole('button', { name: `${action} World`, exact: true }).click({
			timeout: interactionTimeout
		});
		await page.getByRole('button', { name: action, exact: true }).click();
		await page
			.getByRole('dialog')
			.filter({ hasText: world.name })
			.getByRole('button', { name: `Confirm ${action.toLowerCase()}` })
			.click();
		const archived = action === 'Archive';
		await expect(
			page.getByText(archived ? 'World archived.' : 'World reopened.', { exact: true })
		).toBeVisible({ timeout: interactionTimeout });

		// The owner receipt can precede Tap. A missing config is not evidence of reopening.
		await expect
			.poll(
				async () => {
					const { config } = (await sceneProjection(page, world, scene)).world;

					return config && config.archived === true;
				},
				{ timeout: projectionTimeout }
			)
			.toBe(archived);
	}

	async function publish(body: string, seq: number) {
		const { uri, cid, status } = await post(page, body);
		expect(['admitted', 'pending']).toContain(status);
		await expect(articles(page).getByText(body, { exact: true })).toBeVisible({
			timeout: projectionTimeout
		});

		return { uri, cid, author: owner.did, place: { seq }, value: { body } };
	}

	const first = await publish(`The river freezes. ${uniqueLabel('p')}`, 0);
	const guest = await browser.newPage();

	try {
		await guest.goto(sceneUrl);
		await expect(articles(guest)).toContainText(first.value.body);
		expect((await sceneProjection(guest, world, scene)).posts).toMatchObject([first]);

		await change('Archive');
		await tab('Overview');
		await expect(page.getByRole('heading', { name: world.name, exact: true })).toBeVisible();
		await expect(page.getByText('Archived', { exact: true })).toBeVisible();
		await expect(open).toHaveCount(0);
		await tab('Play');
		await expect(page.getByRole('group', { name: 'Show', exact: true })).toBeVisible();
		await expect(open).toHaveCount(0);
		await sceneLink.click();
		await expect(articles(page)).toContainText(first.value.body);
		await expect(page.getByRole('textbox', { name: 'Write a post' })).toHaveCount(0);
		await expect(page.getByRole('button', { name: /^(Post|Reply|Quote)$/ })).toHaveCount(0);

		await guest.reload();
		await expect(guest.getByText('Archived', { exact: true })).toBeVisible();
		await expect(articles(guest)).toContainText(first.value.body);
		expect((await sceneProjection(guest, world, scene)).posts).toMatchObject([first]);

		await page.goto(`/w/${encodeURIComponent(world.did)}/play/new`);
		await expect(page.getByRole('heading', { name: 'New scenes are paused' })).toBeVisible();
		await expect(page.getByRole('button', { name: 'Open scene', exact: true })).toHaveCount(0);

		await change('Reopen');
		await tab('Play');
		await expect(open).toBeVisible();
		await sceneLink.click();
		const second = await publish(`The ice breaks. ${uniqueLabel('p')}`, 1);
		await guest.reload();
		await expect(articles(guest)).toContainText([first.value.body, second.value.body]);
		expect((await sceneProjection(guest, world, scene)).posts).toMatchObject([first, second]);

		await tab('Manage');
		const remove = page.getByRole('button', { name: 'Delete World', exact: true });
		await remove.click({ timeout: interactionTimeout });
		await page
			.getByRole('region', { name: 'Delete World' })
			.getByRole('button', { name: 'Delete World', exact: true })
			.click();
		const dialog = page.getByRole('dialog').filter({ hasText: world.name });
		await dialog.getByRole('textbox').fill(world.name);
		await dialog.getByRole('button', { name: 'Delete for good' }).click();
		await expect(page).toHaveURL('/', { timeout: interactionTimeout });
		expect(diagnostics.errors).toEqual([]);

		// Readers lose the World only once the account status has crossed the relay and Tap.
		await expect
			.poll(async () => (await guest.goto(sceneUrl))?.status(), { timeout: projectionTimeout })
			.toBe(404);
	} finally {
		await guest.close();
	}
});
