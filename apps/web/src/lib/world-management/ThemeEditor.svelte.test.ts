import { tick } from 'svelte';
import { afterEach, expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import '../../app.css';
import ThemeEditor from './ThemeEditor.svelte';

afterEach(() => {
	updatePreferences(DEFAULT_PREFERENCES);
});

// A static swatch can look selected even if the draft doesn't update the preview.
it('previews the edited title in both modes', async () => {
	const editor = await render(ThemeEditor, {
		theme: undefined,
		name: 'Harbour',
		description: 'We set out at dawn.'
	});

	const preview = editor.getByRole('figure', { name: 'Theme preview' });
	const title = preview.getByRole('heading', { name: 'Harbour' });

	await editor.getByRole('radio', { name: 'Fantasy' }).click();
	await expect.element(preview).toHaveStyle({ colorScheme: 'light' });
	expect(getComputedStyle(title.element()).fontFamily).toContain('Cormorant Garamond');
	await editor.getByRole('combobox', { name: 'Title face' }).selectOptions('oxanium');
	await editor.getByRole('radio', { name: 'Dark' }).click();
	await expect.element(preview).toHaveStyle({ colorScheme: 'dark' });
	expect(getComputedStyle(title.element()).fontFamily).toContain('Oxanium');
});

// Keeping a preview mounted must not bypass a newly enabled plain appearance.
it('changes a themed title to Motet when the reader turns on plain appearance', async () => {
	const editor = await render(ThemeEditor, { theme: { preset: 'neon' }, name: 'Harbour' });
	const title = editor.getByRole('heading', { name: /Harbour/i }).element();

	expect(getComputedStyle(title).fontFamily).toContain('Oxanium');
	updatePreferences({ plain: true });
	await tick();
	expect(getComputedStyle(title).fontFamily).not.toContain('Oxanium');
});
