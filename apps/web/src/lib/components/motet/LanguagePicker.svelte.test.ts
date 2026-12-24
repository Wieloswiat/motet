import { expect, it } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import WorldLanguage from '#lib/world-management/WorldLanguage.svelte';
import '../../../app.css';
import LanguagePicker from './LanguagePicker.svelte';

// A search or a stray Enter must not replace a regional tag with the first listed language.
it('keeps the World’s exact language until the owner commits the active match on a phone', async () => {
	await page.viewport(320, 640);
	const details = { displayName: 'Harbour', joinPolicy: 'invite', config: { language: 'pt-BR' } };
	const screen = await render(WorldLanguage, { details });
	const input = screen.getByRole('combobox', { name: 'Main language' });
	await input.click();
	await userEvent.keyboard('{Enter}');
	await input.fill('  FRANCAIS ');
	await expect.element(screen.getByRole('option', { name: /Français/ })).toBeVisible();
	await userEvent.keyboard('{Escape}');
	await expect.element(input).toHaveValue('pt-BR');
	await expect.element(input).toHaveFocus();
	await input.fill('no match here');
	await expect.element(input).not.toHaveAttribute('aria-activedescendant');
	await userEvent.keyboard('{Enter}');
	await userEvent.tab();
	await expect.element(screen.getByRole('listbox')).not.toBeInTheDocument();
	expect(details.config.language).toBe('pt-BR');
	await input.fill('slo');
	const slovenian = screen.getByRole('option', { name: /Slovenian/ });
	await userEvent.keyboard('{ArrowDown}');
	await expect.element(input).toHaveAttribute('aria-activedescendant', slovenian.element().id);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await userEvent.keyboard('{Enter}');
	expect(details.config.language).toBe('sl');
});

// A code such as es can also occur in another language’s name. Selecting it must not
// pick that other language or rebuild the player’s preferences from the catalogue.
it('prioritises a code and toggles only the requested language across keyboard and pointer input', async () => {
	const screen = await render(LanguagePicker, {
		pid: 'read',
		label: 'Languages',
		value: ['sr-Latn-RS']
	});

	const input = screen.getByRole('combobox', { name: 'Languages' });
	const spanish = screen.getByRole('option', { name: /Spanish/ });
	await input.fill('ES');
	await userEvent.keyboard('{Enter}');
	await expect.element(spanish).toHaveAttribute('aria-selected', 'true');
	await expect.element(spanish).toBeInViewport();
	await expect.element(screen.getByRole('button', { name: 'Remove Español' })).toBeVisible();
	await spanish.click();
	await expect.element(spanish).toHaveAttribute('aria-selected', 'false');
	await expect.element(input).toHaveFocus();
	await input.fill('Korean');
	await screen.getByRole('option', { name: /한국어/ }).click();
	const remove = screen.getByRole('button', { name: 'Remove 한국어' });
	await userEvent.keyboard('{Backspace}');
	await expect.element(remove).toHaveFocus();
	await userEvent.keyboard('{Backspace}');
	await expect.element(remove).not.toBeInTheDocument();
	await expect.element(input).toHaveFocus();
	await expect.element(screen.getByRole('button', { name: 'Remove sr-Latn-RS' })).toBeVisible();
});
