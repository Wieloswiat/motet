import { expect, test, type Locator, type Page } from '@playwright/test';
import {
	at_motet_pilot_editpost as edits,
	at_motet_pilot_posthistory as history
} from '@motet/lexicons';
import {
	app,
	createWorld,
	interactionTimeout,
	inviteToScene,
	openPublicScene,
	post,
	projectionTimeout,
	sceneProjection,
	signUp
} from './journey-support.js';
import { attachRoll, expectWorldRoll } from './roll-support.js';

const original = 'I raise the blue flag at dusk.';
const correction = 'I raise the red flag at dawn.';
const answer = 'I wait until sunset for the blue signal.';
const character = 'Kestrel';
const roll = { count: 4, sides: 20, modifier: 2 };

// A mention only highlights a post the reader would already receive.
async function followMentions(page: Page) {
	await page.getByRole('button', { name: 'Notify me', exact: true }).click();
	const watch = page.getByRole('switch', { name: 'Watch this scene' });
	await watch.click();
	await expect(watch).toBeChecked();
	await page.getByRole('link', { name: 'Notification settings' }).click();
	const mentions = page.getByRole('switch', { name: 'Highlight public mentions' });
	await expect(mentions).toBeChecked({ checked: false });
	await mentions.click();
	await expect(mentions).toBeChecked();
}

async function attachFlags(page: Page) {
	const images = await page.evaluate(() => {
		const canvas = document.createElement('canvas');
		const pen = canvas.getContext('2d');

		if (!pen) throw new Error('Canvas unavailable');
		canvas.height = 48;

		return ['blue', 'red'].map((color, index) => {
			canvas.width = index ? 96 : 48;
			pen.fillStyle = color;
			pen.fillRect(0, 0, canvas.width, canvas.height);

			return canvas.toDataURL('image/jpeg').split(',')[1];
		});
	});

	await page.getByLabel('Attach images').setInputFiles(
		images.map((image, index) => ({
			name: `flag-${index}.jpg`,
			mimeType: 'image/jpeg',
			buffer: Buffer.from(image, 'base64')
		}))
	);
	await page.getByLabel('Describe image 1').fill('Square blue flag');
	await page.getByLabel('Describe image 2').fill('Long red flag');
}

async function expectGallery(article: Locator) {
	// The right caption with a missing blob or the previous image is not a successful load.
	await article.getByRole('button', { name: 'View 2 images' }).click();
	await expect(article.getByRole('img', { name: 'Square blue flag' })).toHaveJSProperty(
		'naturalWidth',
		48
	);
	await article.getByRole('button', { name: 'Next image' }).click();
	await expect(article.getByRole('img', { name: 'Long red flag' })).toHaveJSProperty(
		'naturalWidth',
		96
	);
	await article.getByRole('button', { name: 'Hide 2 images' }).click();
}

async function expectBody(article: Locator, text: string) {
	const body = article.locator('.m-post__body');
	await expect(body).toBeVisible({ timeout: projectionTimeout });
	await expect(body).toHaveText(text);
}

async function expectComparison(article: Locator, name: string, current: string) {
	await article.getByRole('button', { name, exact: true }).click();
	const comparison = article.page().getByRole('dialog', { name, exact: true });
	await expect(comparison.getByRole('paragraph')).toHaveText([original, current], {
		timeout: interactionTimeout
	});
	await comparison.getByRole('button', { name: 'Close' }).click();
}

// Treating an edit as another post could reroll the dice, reopen a read mention,
// or make an earlier reply appear to answer prose its author never saw.
test('a correction keeps the roll and read mention until withdrawal hides the original', async ({
	page: owner,
	browser
}) => {
	test.setTimeout(420_000);
	const host = await signUp(owner);
	const world = await createWorld(owner);
	const scene = await openPublicScene(owner, world, host);
	const sceneUrl = owner.url();
	await followMentions(owner);
	const context = await browser.newContext({ baseURL: app });

	try {
		const author = await context.newPage();
		const player = await signUp(author);
		await author.goto('/characters');
		await author.getByLabel('Name', { exact: true }).fill(character);
		await author.getByRole('button', { name: 'Publish character' }).click();
		await expect(
			author.getByRole('heading', { name: character, exact: true, level: 1 })
		).toBeVisible({ timeout: interactionTimeout });
		await owner.goto(sceneUrl);
		await inviteToScene(owner, author, player, world.did);

		await author.goto(sceneUrl);
		await author.getByText('Mention players', { exact: true }).click();
		await author.getByRole('checkbox', { name: host.did }).check();
		await author.getByRole('button', { name: 'Choose character' }).click();
		await author.getByLabel('Character', { exact: true }).selectOption({ label: character });
		await attachFlags(author);
		await attachRoll(author, roll);
		const { uri, cid } = await post(author, original);
		const byline = `Post by @${player.handle} as ${character}`;
		const own = author.getByRole('article', { name: byline, exact: true });
		await expectBody(own, original);
		const posts = async () => (await sceneProjection(owner, world, scene)).posts;
		const [first] = await posts();
		expect(first).toMatchObject({ uri, cid, author: player.did, value: { mentions: [host.did] } });

		await owner.goto('/inbox');
		const inbox = owner.getByRole('region', { name: 'Inbox', exact: true });
		const mention = inbox.getByRole('link', { name: /Mentioned you/ });
		await expect(mention).toContainText(original);
		await expect(mention).toHaveAccessibleName(/Unread:/);
		await inbox.getByRole('button', { name: /^Mark all .*posts as read$/ }).click();
		await expect(mention).not.toHaveAccessibleName(/Unread:/);
		await mention.click();

		const articles = owner.getByRole('region', { name: 'Admitted posts' });
		const story = articles.getByRole('article', { name: byline, exact: true });
		const reply = articles.getByRole('article', { name: `Post by @${host.handle}`, exact: true });
		await expectBody(story, original);
		await expect(story.getByText('Place 1', { exact: true })).toBeVisible();
		await expectWorldRoll(story, roll, first.roll);
		await expectGallery(story);
		await story.getByRole('button', { name: 'Post actions' }).click();
		await story
			.getByRole('group', { name: 'Post actions' })
			.getByRole('button', { name: 'Reply', exact: true })
			.click();
		await expect(owner.getByText(/Replying to place 1/)).toBeVisible();
		const response = await post(owner, answer);
		await expectBody(reply, answer);

		// Lose the receipt after sending the real edit. Retry only after it has replaced the original.
		const endpoint = `${app}/xrpc/${edits.EditPostNsid}`;
		let sent: string | null = null;
		await author.route(
			endpoint,
			async (route) => {
				sent = route.request().postData();
				const result = await route.fetch();
				expect(result.status()).toBe(200);
				await route.abort();
			},
			{ times: 1 }
		);
		await own.getByRole('button', { name: 'Edit post' }).click();
		const edit = author.getByRole('dialog', { name: 'Edit public post · Place 1' });
		const draft = edit.getByRole('textbox', { name: 'Post text' });
		await expect(draft).toHaveValue(original);
		await draft.fill(correction);
		await edit.getByRole('button', { name: 'Publish edit' }).click();
		await expect(edit.getByRole('alert')).toContainText('Could not confirm the edit', {
			timeout: interactionTimeout
		});
		await expect.poll(posts, { timeout: projectionTimeout }).toMatchObject([
			{ uri, place: first.place, roll: first.roll, value: { body: correction } },
			{ uri: response.uri, cid: response.cid, value: { reply: { uri, cid } } }
		]);

		const [receipt] = await Promise.all([
			author.waitForResponse(endpoint, { timeout: interactionTimeout }),
			edit.getByRole('button', { name: 'Retry edit' }).click()
		]);

		expect(receipt.request().postData()).toBe(sent);
		await expect(own.getByText(/Edit accepted/)).toBeVisible();
		await author.reload();
		await expectBody(own, correction);

		await owner.goto('/inbox');
		await expect(mention).toContainText(correction);
		await expect(mention).not.toHaveAccessibleName(/Unread:/);
		await owner
			.getByRole('navigation', { name: 'Inbox filters' })
			.getByRole('button', { name: /^Unread/ })
			.click();
		await expect(owner.getByText('No unread public posts.')).toBeVisible();
		await owner.goto(sceneUrl);
		await expect(articles.getByRole('article')).toHaveCount(2);
		await expectBody(story, correction);
		await expect(story.getByText('Edited', { exact: true })).toBeVisible();
		await expect(story.getByText('Place 1', { exact: true })).toBeVisible();
		await expectWorldRoll(story, roll, first.roll);
		await expectGallery(story);
		await expectComparison(story, 'Earlier versions', correction);
		await expectBody(reply, answer);
		await expectComparison(reply, 'Version replied to', answer);

		await own.getByRole('button', { name: 'Delete post', exact: true }).click();
		await author
			.getByRole('dialog', { name: 'Delete your public post at place 1?' })
			.getByRole('button', { name: 'Delete post' })
			.click();
		await expect
			.poll(posts, { timeout: projectionTimeout })
			.toMatchObject([{ uri: response.uri, cid: response.cid }]);
		await owner.reload();
		await expectBody(reply, answer);
		await expect(articles.getByRole('article')).toHaveCount(1);
		await expect(reply.getByText('Place 2', { exact: true })).toBeVisible();

		const [denied] = await Promise.all([
			owner.waitForResponse(`${app}/xrpc/${history.PostHistoryNsid}`, {
				timeout: interactionTimeout
			}),
			reply.getByRole('button', { name: 'Version replied to' }).click()
		]);

		expect(denied.status()).toBe(404);
		const unavailable = owner.getByRole('dialog', { name: 'Version replied to' });
		await expect(unavailable.getByRole('status')).toHaveText('Version unavailable');
		await expect(unavailable).not.toContainText(original);
		await expect(unavailable).not.toContainText(correction);
	} finally {
		await context.close();
	}
});
