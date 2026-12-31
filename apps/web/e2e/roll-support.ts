import { expect, type Locator, type Page } from '@playwright/test';
import type { at_motet_pilot_dicedefs as dice } from '@motet/lexicons';

export async function attachRoll(page: Page, request: dice.Request): Promise<void> {
	await page.getByRole('button', { name: 'Add roll' }).click();
	await page.getByRole('spinbutton', { name: 'Dice count' }).fill(String(request.count));
	await page
		.getByRole('combobox', { name: 'Die size' })
		.selectOption({ label: `d${request.sides}` });
	await page.getByRole('spinbutton', { name: 'Modifier' }).fill(String(request.modifier));
}

// Check the admitted result against the request, not against a particular random draw.
export async function expectWorldRoll(
	article: Locator,
	request: dice.Request,
	result: dice.Result | undefined,
	label: 'World roll' | 'Requested roll' = 'World roll'
): Promise<void> {
	if (!result) throw new Error('Missing World roll');
	const { faces, total } = result;
	expect(result).toEqual({ ...request, faces, total });
	expect(faces).toHaveLength(request.count);
	let sum = request.modifier;

	for (const face of faces) {
		expect(Number.isInteger(face)).toBe(true);
		expect(face).toBeGreaterThanOrEqual(1);
		expect(face).toBeLessThanOrEqual(request.sides);
		sum += face;
	}

	expect(total).toBe(sum);

	const roll = article.getByRole('figure', { name: label });
	await expect(roll).toBeVisible();
	await expect(roll.getByRole('listitem')).toHaveText(faces.map(String));
	await expect(roll.getByText(new RegExp(`^Total\\s*${total}$`))).toBeVisible();
}
