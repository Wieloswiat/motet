import { tick } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import ThemeEditor from './ThemeEditor.svelte';
import WorldManager from './WorldManager.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const revision = 'latest';

const details = {
	displayName: 'Harbour',
	joinPolicy: 'invite',
	config: { theme: { preset: 'neon' }, rules: 'No spoilers.' }
};

const settings = { world, revision, public: true, membersOnly: false, details };
const former = { preset: 'vellum', primary: '#eeeeee' };

const history = [
	{ rev: '3jzfcijpj2z2b', theme: { preset: 'ledger' } },
	{ rev: '3jzfcijpj2z2a', theme: former }
];

afterEach(() => {
	vi.unstubAllGlobals();
	updatePreferences(DEFAULT_PREFERENCES);
});

// Browsing a past version must not silently overwrite the draft, bypass reader
// preferences, or publish anything under the historical revision.
it('previews separately and restores only the chosen theme under the current revision', async () => {
	await page.viewport(390, 844);

	const requests = replies(
		Response.json(settings),
		Response.json({ world, revision, history }),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Theme').click();
	await button('Earlier versions').click();
	const earlier = screen.getByRole('figure', { name: 'Earlier theme preview' });
	const draft = screen.getByRole('figure', { name: 'Theme preview', exact: true });
	const title = earlier.getByRole('heading', { name: /Harbour/i });
	await screen.getByRole('combobox', { name: 'Earlier theme' }).selectOptions('3jzfcijpj2z2a');
	expect(getComputedStyle(title.element()).fontFamily).toContain('Cormorant Garamond');
	expect(getComputedStyle(draft.getByRole('heading').element()).fontFamily).toContain('Oxanium');
	updatePreferences({ plain: true });
	await tick();
	expect(getComputedStyle(title.element()).fontFamily).not.toContain('Cormorant Garamond');
	updatePreferences(DEFAULT_PREFERENCES);
	await expect.element(button('Save changes')).toBeDisabled();
	await button('Restore theme').click();
	await expect.element(earlier).not.toBeInTheDocument();
	expect(getComputedStyle(draft.getByRole('heading').element()).fontFamily).toContain(
		'Cormorant Garamond'
	);
	expect(requests).toEqual([
		{ world, actor, action: 'get' },
		{ world, actor, revision }
	]);
	await button('Save changes').click();
	await expect.element(button('Retry save')).toBeVisible();
	expect(requests[2]).toEqual({
		world,
		actor,
		action: 'save',
		revision,
		op: expect.any(String),
		details: { ...details, config: { ...details.config, theme: former } }
	});
});

// A late reply for another editor must not provide a restorable theme.
it('rejects history for a different World or an earlier settings revision', async () => {
	replies(
		Response.json({ world: actor, revision, history }),
		Response.json({ world, revision: 'old', history })
	);

	const editor = await render(ThemeEditor, {
		theme: details.config.theme,
		history: { world, actor, revision }
	});

	await editor.getByRole('button', { name: 'Earlier versions' }).click();
	const restore = editor.getByRole('button', { name: 'Restore theme' });
	await expect.element(editor.getByRole('alert')).toBeVisible();
	await expect.element(restore).not.toBeInTheDocument();
	await editor.getByRole('button', { name: 'Try again' }).click();
	await expect.element(editor.getByRole('alert')).toBeVisible();
	await expect.element(restore).not.toBeInTheDocument();
});

// Private play does not read the public settings or show their history.
it('keeps public themes and their history out of the members-only editor', async () => {
	await page.viewport(390, 844);
	const requests = replies(Response.json({ ...settings, public: false, membersOnly: true }));
	// Count GETs too: the public theme library reads account records without a body.
	const fetches = vi.fn(fetch);
	vi.stubGlobal('fetch', fetches);
	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	await screen.getByRole('button', { name: 'About and rules' }).click();
	await expect.element(screen.getByRole('textbox', { name: 'About' })).toBeVisible();
	await screen.getByRole('button', { name: 'Manage', exact: true }).click();
	await screen.getByRole('button', { name: 'Theme', exact: true }).click();
	await screen.getByRole('combobox', { name: 'Title face' }).selectOptions('cormorant');
	await expect.element(screen.getByRole('button', { name: 'Save changes' })).toBeEnabled();
	await expect
		.element(screen.getByRole('button', { name: 'Save as new theme' }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Earlier versions' }))
		.not.toBeInTheDocument();
	expect(fetches).toHaveBeenCalledTimes(1);
	expect(requests).toEqual([{ world, actor, action: 'get', membersOnly: true }]);
});
