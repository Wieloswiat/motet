import { compileWorld } from '@motet/design/engine';
import { render } from 'vitest-browser-svelte';
import { afterEach, expect, it } from 'vitest';
import '../app.css';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import { saveWorldReader } from '#lib/motet/theme-reader.js';
import { themeRecord } from '#lib/motet/theme.js';
import HomePage from './+page.svelte';
import HomeCard, { cardMode } from './HomeCard.svelte';

const did = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';

const world = {
	did,
	displayName: 'Hollowmere',
	handle: 'hollow.example.net',
	config: { theme: { preset: 'hollow' } }
};

function clearWorldReaderCookies() {
	for (const path of ['/', '/w']) {
		document.cookie = `motet_world_reader=; Path=${path}; Max-Age=0; SameSite=Lax; Secure`;
	}
}

afterEach(() => {
	clearWorldReaderCookies();
	updatePreferences(DEFAULT_PREFERENCES);
});

// A World's preferred dark palette must not override System or the card's own override.
it('uses a World preferred mode only for World default, never System', () => {
	expect(cardMode('world', 'dark', false)).toBe('dark');
	expect(cardMode(undefined, 'dark', false)).toBe('light');
	expect(cardMode(undefined, 'light', true)).toBe('dark');
	expect(cardMode('light', 'dark', true)).toBe('light');
});

// Selecting World default, or a per-World light override, must shape the card palette.
it('compiles a dark themed card in World default and its per-World override', async () => {
	updatePreferences({ ...DEFAULT_PREFERENCES, theme: 'world' });

	const screen = await render(HomeCard, {
		entry: world,
		reader: { ...DEFAULT_PREFERENCES, theme: 'world' }
	});

	await expect.element(screen.getByRole('link')).toHaveAttribute('data-mode', 'dark');
	await screen.unmount();

	saveWorldReader(did, { mode: 'light' });

	const overridden = await render(HomeCard, {
		entry: world,
		reader: { ...DEFAULT_PREFERENCES, theme: 'world' }
	});

	await expect.element(overridden.getByRole('link')).toHaveAttribute('data-mode', 'light');
});

// A shelf that keeps its first cookie snapshot would ignore overrides saved while Home was away.
it('restores a World override without darkening its neighbour and applies live contrast to both', async () => {
	updatePreferences({ ...DEFAULT_PREFERENCES, theme: 'light' });

	const neighbour = {
		...world,
		did: 'did:plc:south',
		displayName: 'South',
		handle: 'south.example.net'
	};

	const screen = await render(HomePage, {
		data: {
			session: null,
			offerSignup: false,
			memberPlayEnabled: false,
			yours: null,
			discover: { worlds: [world, neighbour] }
		}
	});

	const shelf = screen.getByRole('region', { name: 'Discover' });
	const north = shelf.getByRole('link', { name: /Hollowmere/ });
	const south = shelf.getByRole('link', { name: /South/ });
	await expect.element(north).toHaveAttribute('data-mode', 'light');

	saveWorldReader(did, { mode: 'dark' });
	window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
	await expect.element(north).toHaveAttribute('data-mode', 'dark');
	await expect.element(south).toHaveAttribute('data-mode', 'light');

	updatePreferences({ highContrast: true });
	const record = themeRecord(world.config.theme);

	for (const [card, mode] of [
		[north, 'dark'],
		[south, 'light']
	] as const) {
		const { palette } = compileWorld(record, { mode, contrast: 'high' });
		await expect
			.element(card)
			.toHaveStyle({ color: palette.hex.ink, backgroundColor: palette.hex.surface });
	}
});
