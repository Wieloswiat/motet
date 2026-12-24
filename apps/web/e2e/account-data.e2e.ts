import { readFile } from 'node:fs/promises';
import { expect, test, type Page } from '@playwright/test';
import {
	at_motet_pilot_auth_getsession as session,
	at_motet_pilot_character as character
} from '@motet/lexicons';
import {
	app,
	createWorld,
	currentSession,
	interactionTimeout,
	openPublicScene,
	pds,
	projectionTimeout,
	signIn,
	signUp
} from './journey-support.js';

// Clearing just this browser leaves Alice signed in elsewhere. Selecting the
// next saved grant there would silently make Bob the writer in Alice’s place.
test('signing out everywhere keeps the other browser’s saved account behind fresh sign-in', async ({
	page,
	browser
}) => {
	test.setTimeout(360_000);
	const other = await browser.newContext({ baseURL: app });

	try {
		const remote = await other.newPage();
		const bob = await signUp(remote);
		const alice = await signUp(remote);
		await remote.goto('/settings#account');
		const account = remote.getByRole('region', { name: 'Account', exact: true });
		const switchToBob = account.getByRole('button', { name: `Switch to ${bob.handle}` });
		await expect(switchToBob).toBeVisible();

		await page.goto('/sign-in');
		await signIn(page, alice);
		await publishCard(page, 'Osprey', true);
		const href = await page.getByRole('link', { name: 'Public view' }).getAttribute('href');

		if (!href) throw new Error('Missing public card link');

		const world = await createWorld(page);
		await openPublicScene(page, world, alice);
		const overview = await other.newPage();
		await overview.goto(`/w/${encodeURIComponent(world.did)}`);
		await expect(overview.getByRole('heading', { name: world.name })).toBeVisible();
		await overview.getByRole('button', { name: 'Watch', exact: true }).click();
		await expect(overview.getByRole('switch', { name: 'Watch this World' })).toBeVisible();
		const scene = await other.newPage();
		await scene.goto(page.url());
		await scene.getByRole('button', { name: 'Full editor' }).click();
		const reply = scene.getByRole('textbox', { name: 'Write a post' });
		await reply.fill('We follow the tide.');
		const opening = await other.newPage();
		await opening.goto(`/w/${encodeURIComponent(world.did)}/play/new`);
		const first = opening.getByRole('textbox', { name: 'Opening post' });
		await first.fill('The water is rising.');

		await page.goto('/settings#account');
		await expect(page.getByRole('link', { name: 'Add account' })).toBeVisible();
		page.once('dialog', (dialog) => dialog.accept());
		await page.getByRole('button', { name: 'Sign out everywhere' }).click();
		await expect(page).toHaveURL(`${app}/sign-in`);

		// No navigation, user input or cross-tab broadcast wakes the other browser.
		for (const tab of [remote, overview, scene, opening]) {
			const lock = tab.getByRole('dialog', { name: 'Check your account' });
			await expect(lock.getByRole('alert')).toContainText('signed out', {
				timeout: interactionTimeout
			});
			await tab.keyboard.press('Escape');
			await expect(lock).toBeVisible();
		}

		await expect(remote.getByText(bob.handle, { exact: true })).toHaveCount(0);

		for (const tab of [page, remote]) {
			const result = await tab.request.get(`${app}/xrpc/${session.GetSessionNsid}`);
			expect(result.status()).toBe(401);
		}

		const list = await remote.request.get(`${app}/oauth/accounts`);
		expect(await list.json()).toEqual({ accounts: [] });

		// Wait for indexing as a guest. The browser with the revoked grant
		// must still be able to read the same public card on its first visit.
		await expect
			.poll(
				async () => {
					const response = await page.request.get(href, { maxRedirects: 0 });

					if (response.status() === 404) return false;
					expect(response.status()).toBe(200);

					return true;
				},
				{ timeout: projectionTimeout }
			)
			.toBe(true);
		expect((await remote.goto(href))?.status()).toBe(200);
		await expect(remote.getByRole('heading', { name: 'Osprey', exact: true })).toBeVisible();
		await expect(remote.getByRole('link', { name: 'Manage card' })).toHaveCount(0);
		// The card HTML can load anonymously while its portrait still sends the revoked cookie.
		const portrait = remote.getByRole('article').locator('img');
		await expect(portrait).toBeVisible();
		await expect(portrait).toHaveJSProperty('naturalWidth', 36);
		await remote.goto('/settings#account');
		const signInLink = account.getByRole('link', { name: 'Sign in', exact: true });
		await expect(signInLink).toBeVisible();
		await expect(account).not.toContainText(bob.handle);
		await signInLink.click();
		await remote.getByLabel('Your handle').fill(alice.handle);
		await remote.getByRole('button', { name: 'Continue', exact: true }).click();
		await expect(remote.getByRole('alert')).toContainText('same account');
		await signIn(remote, alice, 'Sign in and keep accounts');
		await expect(account.getByText(alice.did)).toBeVisible();
		// The account guard must release both editors without reloading or sending their text.
		await reply.click();
		await expect(reply).toHaveValue('We follow the tide.');
		await first.click();
		await expect(first).toHaveValue('The water is rising.');
		await switchToBob.click();
		await expect(remote).toHaveURL(`${app}/`);
		expect((await currentSession(remote)).did).toBe(bob.did);
	} finally {
		await other.close();
	}
});

async function publishCard(page: Page, name: string, withPortrait = false) {
	await page.goto('/characters');
	await page.getByLabel('Name', { exact: true }).fill(name);

	if (withPortrait) {
		const png = await page.evaluate(() => {
			const canvas = document.createElement('canvas');
			canvas.width = 36;
			canvas.height = 48;

			return canvas.toDataURL().split(',')[1];
		});

		await page.getByLabel('Portrait', { exact: true }).setInputFiles({
			name: 'portrait.png',
			mimeType: 'image/png',
			buffer: Buffer.from(png, 'base64')
		});
		await expect(page.getByRole('button', { name: 'Remove portrait' })).toBeVisible();
	}

	await page.getByRole('button', { name: 'Publish character' }).click();
	await expect(page.getByRole('heading', { name, exact: true, level: 1 })).toBeVisible({
		timeout: interactionTimeout
	});
}

async function publicCards(page: Page, repo: string) {
	const response = await page.request.get(`${pds}/xrpc/com.atproto.repo.listRecords`, {
		params: { repo, collection: character.CharacterNsid }
	});

	expect(response.status()).toBe(200);

	const { records }: { records: { uri: string; cid: string; value: character.Character }[] } =
		await response.json();

	return records;
}

// An export of projected summaries loses the original record. Deleting by
// address alone would remove edits made after the player opened the review.
test('Settings downloads the public cards and deletes only the reviewed version at the host', async ({
	page
}) => {
	test.setTimeout(240_000);
	const author = await signUp(page);
	await publishCard(page, 'Finch');
	await publishCard(page, 'Lark');
	const before = await publicCards(page, author.did);
	expect(before).toHaveLength(2);
	const index = before.findIndex(({ value }) => value.name === 'Lark');
	const target = before[index];

	if (!target) throw new Error('Missing published card');
	const settings = await page.context().newPage();
	await settings.goto('/settings#data');
	const records = settings.getByRole('region', { name: 'Public Motet records' });
	await records
		.getByRole('combobox', { name: 'Record type' })
		.selectOption({ label: 'Characters' });
	await records.getByRole('button', { name: 'View public records' }).click();

	const [download] = await Promise.all([
		settings.waitForEvent('download'),
		records.getByRole('button', { name: 'Download page as JSON' }).click()
	]);

	expect(JSON.parse(await readFile(await download.path(), 'utf8'))).toEqual({
		collection: character.CharacterNsid,
		page: 1,
		records: before
	});

	const review = records.getByRole('button', { name: `Review record ${index + 1}` });
	const dialog = settings.getByRole('dialog', { name: 'Review public record' });
	const confirm = dialog.getByRole('checkbox');
	const remove = dialog.getByRole('button', { name: 'Delete permanently' });
	await review.click();
	await expect(dialog).toContainText(target.uri);
	await expect(dialog).toContainText(target.cid);
	await confirm.check();
	await page.getByRole('button', { name: 'Edit card' }).click();
	await page.getByLabel('Name', { exact: true }).fill('Skylark');
	await page.getByRole('button', { name: 'Publish changes' }).click();
	await expect(page.getByRole('heading', { name: 'Skylark', exact: true })).toBeVisible({
		timeout: interactionTimeout
	});
	await remove.click();
	await expect(records.getByRole('alert')).toContainText('record changed', {
		timeout: interactionTimeout
	});
	const updated = (await publicCards(page, author.did)).find(({ uri }) => uri === target.uri);

	if (!updated) throw new Error('Stale deletion removed the new card');
	expect(updated.value.name).toBe('Skylark');
	await records.getByRole('button', { name: 'Refresh page' }).click();
	await review.click();
	await expect(dialog).toContainText(updated.cid);
	await expect(remove).toBeDisabled();
	await confirm.check();
	await remove.click();
	await expect(records.getByRole('status')).toContainText('no longer has this record', {
		timeout: interactionTimeout
	});
	await expect(records).toContainText('Finch');
	await expect(records).not.toContainText('Skylark');
	expect(await publicCards(page, author.did)).toEqual(
		before.filter(({ uri }) => uri !== target.uri)
	);
});
