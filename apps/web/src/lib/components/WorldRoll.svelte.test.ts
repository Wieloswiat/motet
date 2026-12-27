import '@motet/design/engine';
import { expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import WorldRoll from './WorldRoll.svelte';

function drawnFace(item: Element) {
	const image = item.querySelector('[aria-hidden=true]');

	if (!image?.checkVisibility()) return null;

	const style = getComputedStyle(image, '::before');

	return style.fontFamily === 'Dicefont' ? style.content : null;
}

// DiceFont sorts names alphabetically. A simple offset draws a different face
// for double-digit dice, even though a screen reader still reads the right number.
it.each([2, 4, 6, 8, 10, 12, 20])(
	'draws each d%i face in order without changing its text',
	async (sides) => {
		const faces = Array.from({ length: sides }, (_, i) => i + 1);
		const total = (sides * (sides + 1)) / 2 - 3;

		const screen = await render(WorldRoll, {
			roll: { sides, count: sides, faces, modifier: -3, total }
		});

		const roll = screen.getByRole('figure', { name: 'World roll' });
		const dice = roll.getByRole('list', { name: 'Dice faces' }).getByRole('listitem');
		const design = window.Motet.DiceRoll({ label: '', expr: '', sides, results: faces, total });

		const expected = Array.from(design.querySelectorAll('[aria-hidden=true]'), (die) =>
			JSON.stringify(die.textContent)
		);

		await document.fonts.ready;
		await expect.poll(() => dice.elements().map(drawnFace)).toEqual(expected);
		expect(dice.elements().map((item) => item.textContent?.trim())).toEqual(faces.map(String));
		await expect.element(roll.getByText(`${sides}d${sides}-3`)).toBeVisible();
		await expect.element(roll.getByText(new RegExp(`^Total\\s*${total}$`))).toBeVisible();
	}
);

// A glyph from the previous result must not hide a percentile or custom die.
it('shows all twenty numbers and the modified total on a narrow post after a polyhedral roll', async () => {
	const screen = await render(WorldRoll, {
		roll: { count: 1, sides: 20, faces: [17], modifier: 0, total: 17 }
	});

	screen.container.style.container = 'stream / inline-size';
	screen.container.style.width = '232px';
	const roll = screen.getByRole('figure', { name: 'World roll' });
	const dice = roll.getByRole('listitem');
	await document.fonts.ready;

	for (const sides of [100, 1000]) {
		const faces = Array.from({ length: 20 }, () => sides);
		const total = 20 * sides + 1000;
		await screen.rerender({ roll: { count: 20, sides, faces, modifier: 1000, total } });
		await expect.element(roll.getByText(`20d${sides}+1000`)).toBeVisible();
		await expect.element(roll.getByText(new RegExp(`^Total\\s*${total}$`))).toBeVisible();
		expect(dice.elements().map((item) => item.textContent?.trim())).toEqual(faces.map(String));

		for (const item of dice.elements()) {
			expect(item.querySelector('[aria-hidden=true]')).toBeNull();
			expect(item.scrollWidth).toBeLessThanOrEqual(item.clientWidth);
		}

		expect(roll.element().scrollWidth).toBeLessThanOrEqual(roll.element().clientWidth);
	}
});
