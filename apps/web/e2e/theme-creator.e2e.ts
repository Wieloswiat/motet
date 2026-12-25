import { expect, test, type Locator, type Page } from '@playwright/test';
import {
	at_motet_pilot_getworld as getWorld,
	at_motet_pilot_manageworld as manageWorld
} from '@motet/lexicons';
import {
	app,
	collectBrowserErrors,
	createWorld,
	interactionTimeout,
	projectionTimeout,
	signUp
} from './journey-support.js';

const draftKey = 'motet.themeCreator.draft.v1';

const standalone = JSON.stringify({
	engine: 2,
	name: 'Unpublished standalone draft',
	record: { palette: { primary: '#812739' }, material: { grain: 3 } }
});

async function cancelEdit(page: Page, cancel: Locator, decision: 'keep' | 'discard') {
	const answer = page
		.waitForEvent('dialog', { timeout: interactionTimeout })
		.then(async (prompt) => {
			if (decision === 'discard') await prompt.accept();
			else await prompt.dismiss();
			expect(prompt.type()).toBe('confirm');
		});

	await Promise.all([answer, cancel.click()]);
}

// A shared draft could overwrite standalone work. Treating Apply as Save could
// publish an experiment, and restoring an entire old configuration could undo newer rules.
test('Theme Creator and history edit only the World draft until the owner saves', async ({
	page,
	request
}) => {
	test.setTimeout(180_000);
	const diagnostics = collectBrowserErrors(page);
	const { did: actor } = await signUp(page);
	const world = await createWorld(page, undefined, diagnostics);
	await page.evaluate(([key, value]) => localStorage.setItem(key, value), [draftKey, standalone]);

	const section = (name: string) =>
		page
			.getByRole('navigation', { name: 'Manage', exact: true })
			.getByRole('button', { name, exact: true })
			.click({ timeout: interactionTimeout });

	const button = (name: string) => page.getByRole('button', { name, exact: true });
	const save = button('Save changes');
	const card = page.getByRole('figure', { name: 'Theme preview', exact: true });
	const dialog = page.getByRole('dialog', { name: 'Theme Creator' });
	const editor = dialog.frameLocator('iframe[title="Theme Creator"]');
	const preview = editor.frameLocator('iframe[title="Theme preview"]');
	const apply = editor.getByRole('button', { name: 'Apply', exact: true });
	const cancel = editor.getByRole('button', { name: 'Cancel', exact: true });
	const grain = editor.getByRole('radiogroup', { name: 'Grain', exact: true });

	async function openEditor() {
		await button('Open Theme Creator').click();
		await expect(preview.getByRole('heading', { name: world.name, exact: true })).toBeVisible();
		await expect(apply).toBeDisabled();
		await editor.locator('summary').getByText('Surfaces', { exact: true }).click();
	}

	async function ownerSettings(): Promise<manageWorld.ManageWorldOutput> {
		const response = await page.request.post(`/xrpc/${manageWorld.ManageWorldNsid}`, {
			headers: { origin: app, 'X-Motet-Account': actor },
			data: { action: 'get', actor, world: world.did }
		});

		expect(response.status()).toBe(200);

		return response.json();
	}

	async function publish() {
		const [sent] = await Promise.all([
			page.waitForRequest(`${app}/xrpc/${manageWorld.ManageWorldNsid}`),
			save.click()
		]);

		const input: manageWorld.ManageWorldInput = sent.postDataJSON();
		await expect(page.getByRole('status').filter({ hasText: 'World saved.' })).toBeVisible({
			timeout: interactionTimeout
		});
		const current = await ownerSettings();
		expect(current.details.config).toEqual(input.details?.config);
		await expect
			.poll(
				async () => {
					const response = await request.get(`/xrpc/${getWorld.GetWorldNsid}`, {
						params: { actor: world.did }
					});

					expect(response.status()).toBe(200);
					const projected: getWorld.GetWorldOutput = await response.json();

					return projected.config;
				},
				{ timeout: projectionTimeout }
			)
			.toEqual(current.details.config);

		return current.details.config;
	}

	await page
		.getByRole('navigation', { name: 'World', exact: true })
		.getByRole('link', { name: 'Manage', exact: true })
		.click();
	await section('Theme');
	const original = await ownerSettings();
	const background = await card.evaluate((element) => getComputedStyle(element).backgroundImage);
	await openEditor();
	await expect(grain.getByRole('radio', { name: 'Coarse' })).not.toBeChecked();
	const fine = grain.getByRole('radio', { name: 'Fine' });
	await fine.click();
	await expect(apply).toBeEnabled();
	await cancelEdit(page, cancel, 'keep');
	await expect(fine).toBeChecked();
	await cancelEdit(page, cancel, 'discard');
	await expect(dialog).toBeHidden();
	await expect(save).toBeDisabled();
	await expect(card).toHaveCSS('background-image', background);

	const firstRules = 'Stay in character.';
	const rulesField = page.getByRole('textbox', { name: 'Table rules' });
	await section('About and rules');
	await rulesField.fill(firstRules);
	await section('Theme');
	await openEditor();
	await expect(fine).not.toBeChecked();
	await grain.getByRole('radio', { name: 'Heavy' }).click();
	// Clearing a mistyped colour must remove the error as well as the value, or Apply stays blocked.
	const secondary = editor.getByRole('textbox', { name: 'Secondary', exact: true });
	await secondary.fill('not a colour');
	await apply.click();
	await expect(secondary).toBeFocused();
	await editor.getByRole('button', { name: 'Clear: Secondary' }).click();
	await secondary.press('Control+s');
	await apply.click();
	await expect(dialog).toBeHidden();
	await expect(card).not.toHaveCSS('background-image', background);
	await expect(save).toBeEnabled();
	expect(await ownerSettings()).toEqual(original);
	const first = await publish();
	expect(first?.theme?.secondary).toBeUndefined();
	expect(first).toMatchObject({
		rules: firstRules,
		theme: { advanced: { material: { grain: 4 } } }
	});

	const rules = 'Leave room for everyone to reply.';
	await section('About and rules');
	await rulesField.fill(rules);
	await section('Theme');
	await page.getByRole('radio', { name: 'Fantasy', exact: true }).check();
	const current = await publish();
	expect(current).toMatchObject({ rules, theme: { preset: 'vellum' } });

	await button('Earlier versions').click();
	await button('Restore theme').click({ timeout: interactionTimeout });
	expect((await ownerSettings()).details.config).toEqual(current);
	expect(await publish()).toEqual({ ...current, theme: first?.theme });

	// A fresh editor must enable Apply on shorthand alone, before blur commits it.
	await openEditor();
	const primary = editor.getByRole('textbox', { name: 'Primary', exact: true });
	await primary.fill('#abc');
	await expect(apply).toBeEnabled();
	await expect(primary).toBeFocused();
	await apply.click();
	await expect(page.getByLabel('Primary colour')).toHaveValue('#aabbcc');

	// The library lives in the player's own repo, so it must survive a reload without a World save.
	await button('Save as new theme').click();
	await page.getByRole('textbox', { name: 'Theme name' }).fill('Quarry');
	await button('Save theme').click();
	const quarry = page.getByRole('radio', { name: 'Quarry', exact: true });
	await expect(quarry).toBeChecked({ timeout: interactionTimeout });
	await publish();
	await page.reload();
	await section('Theme');
	await expect(quarry).toBeChecked({ timeout: interactionTimeout });

	expect(await page.evaluate((key) => localStorage.getItem(key), draftKey)).toBe(standalone);
	expect(diagnostics.errors).toEqual([]);
});
