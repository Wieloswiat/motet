import '@motet/design/engine';
import { expect, it } from 'vitest';
import { page, userEvent } from 'vitest/browser';

// Ctrl+S reads the latest input without waiting for blur. Expanding the visible
// shorthand as well would insert the last three digits into an already full field.
it('reports a focused short colour and lets the author keep typing a long one', async () => {
	const picker = window.Motet.ColorPicker({ label: 'Primary', value: '#882233' });
	let latest: string | null = null;
	picker.addEventListener('input', () => (latest = picker.value));
	document.body.append(picker);

	try {
		const field = page.getByRole('textbox', { name: 'Primary' });
		await field.fill('#abc');
		await expect.element(field).toHaveFocus();
		expect(latest).toBe('#aabbcc');
		await userEvent.keyboard('def');
		await expect.element(field).toHaveValue('#abcdef');
		expect(latest).toBe('#abcdef');
	} finally {
		picker.remove();
	}
});
