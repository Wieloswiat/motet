import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import MemberSceneThread from '#lib/member-play/MemberSceneThread.svelte';
import '../../app.css';
import ReaderMenu from './ReaderMenu.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
	updatePreferences(DEFAULT_PREFERENCES);
});

// A styled sample alone would miss a fixed-size post or a stale mounted World.
it('resizes both the reading preview and admitted prose from the keyboard', async () => {
	vi.stubGlobal('fetch', async (url: string) =>
		Response.json(
			url === '/oauth/players'
				? []
				: { revision: '1', content: 'show', spoilers: 'warn', words: [], muted: [], blocked: [] }
		)
	);
	const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

	const reader = await render(MemberSceneThread, {
		actor,
		laterPage: false,
		busy: false,
		onback: vi.fn(),
		onpage: vi.fn(async () => {}),
		scene: {
			title: 'Harbour',
			places: ['We cast off.', 'The sails fill.'].map((body, seq) => ({
				kind: 'post' as const,
				author: actor,
				register: 'in-character' as const,
				body,
				place: { epoch: 1, seq }
			}))
		}
	});

	const settings = await render(ReaderMenu);
	const sample = settings.getByRole('figure').getByRole('paragraph').nth(1);
	const post = reader.getByText('We cast off.');
	const size = settings.getByRole('slider', { name: 'Text size' });
	const next = reader.getByText('The sails fill.');

	const gap = () =>
		next.element().getBoundingClientRect().top - post.element().getBoundingClientRect().bottom;

	await settings.getByRole('radio', { name: 'Compact' }).click();
	await expect.element(next).toBeVisible();
	const compact = gap();
	await settings.getByRole('radio', { name: 'Comfortable' }).click();
	await expect.poll(gap).toBeGreaterThan(compact);
	await settings.getByRole('radio', { name: 'Sans' }).click();
	await settings.getByRole('radio', { name: 'Indented' }).click();
	size.element().focus();
	await userEvent.keyboard('{End}');
	await expect.element(sample).toHaveStyle({ fontSize: '27px', textIndent: '43.2px' });
	await expect.element(post).toHaveStyle({ fontSize: '27px' });
	expect(getComputedStyle(post.element()).fontFamily).toContain('IBM Plex Sans');
	expect(getComputedStyle(sample.element()).fontFamily).toEqual(
		getComputedStyle(post.element()).fontFamily
	);
	await userEvent.keyboard('{Home}');
	await expect.element(post).toHaveStyle({ fontSize: '15.3px' });
	await expect.element(sample).toHaveStyle({ fontSize: '15.3px' });
});

// The account shortcut must not lower a reader's high contrast when switching modes.
it('keeps high contrast when the compact menu changes the page from light to dark', async () => {
	const settings = await render(ReaderMenu);
	const shortcut = await render(ReaderMenu, { compact: true });
	await settings.getByRole('radio', { name: 'Light' }).click();
	const contrast = settings.getByRole('switch', { name: 'High contrast' });
	await contrast.click();
	expect(getComputedStyle(document.documentElement).color).toBe('rgb(13, 22, 28)');
	await shortcut.getByRole('button', { name: 'Dark' }).click();
	await expect.element(settings.getByRole('radio', { name: 'Dark' })).toBeChecked();
	await expect.element(contrast).toBeChecked();
	expect(getComputedStyle(document.documentElement).color).toBe('rgb(232, 246, 254)');
	await shortcut.getByRole('button', { name: 'System' }).click();
	const dark = window.matchMedia('(prefers-color-scheme: dark)').matches;
	expect(getComputedStyle(document.documentElement).color).toBe(
		dark ? 'rgb(232, 246, 254)' : 'rgb(13, 22, 28)'
	);
});
