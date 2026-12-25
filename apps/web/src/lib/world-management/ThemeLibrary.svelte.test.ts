import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { DEFAULT_PREFERENCES, updatePreferences } from '#lib/motet/preferences.js';
import '../../app.css';
import ThemeEditor from './ThemeEditor.svelte';

const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const uri = `at://${actor}/at.motet.pilot.theme/3jzfcijpj2z2a`;

interface Saved {
	rkey: string;
	cid?: string;
	name: string;
	theme: object;
}

let records: object[];
let saves: Saved[];
let outcomes: (Response | undefined)[];

beforeEach(() => {
	// A repo returns object keys in its own order.
	records = [
		{
			uri,
			cid: 'first',
			value: { name: 'Winter', theme: { primary: '#335577', preset: 'vellum' } }
		},
		{ uri: `${uri.slice(0, -1)}b`, cid: 'broken', value: { name: 'Broken', theme: 'red' } }
	];
	saves = [];
	outcomes = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		if (input.includes('accountRecords')) return Response.json({ records });
		const body: Saved = JSON.parse(String(init.body));
		saves.push(body);
		const reply = outcomes.shift();

		return (
			reply ??
			Response.json({ uri: `at://${actor}/at.motet.pilot.theme/${body.rkey}`, cid: 'next' })
		);
	});
});

afterEach(() => {
	vi.unstubAllGlobals();
	updatePreferences(DEFAULT_PREFERENCES);
});

// Editing a copy of Fantasy must neither look like Fantasy nor offer to replace
// an unrelated saved theme.
it('treats an edited starting theme as new and replaces only the saved theme being edited', async () => {
	const screen = await render(ThemeEditor, { theme: undefined, name: 'Harbour', actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const winter = screen.getByRole('radio', { name: 'Winter' });
	await expect.element(winter).not.toBeChecked();
	await expect.element(screen.getByRole('radio', { name: 'Broken' })).not.toBeInTheDocument();
	await expect.element(button('Save as new theme')).not.toBeInTheDocument();

	await winter.click();
	await expect.element(winter).toBeChecked();
	await screen.getByRole('combobox', { name: 'Finish' }).selectOptions('sheen');
	await expect.element(winter).not.toBeChecked();
	await expect.element(button('Update Winter')).toBeVisible();

	const fantasy = screen.getByRole('radio', { name: 'Fantasy' });
	await fantasy.click();
	await expect.element(fantasy).toBeChecked();
	await screen.getByRole('combobox', { name: 'Finish' }).selectOptions('sheen');
	await expect.element(fantasy).not.toBeChecked();
	await expect.element(button('Save as new theme')).toBeVisible();
	await expect.element(button('Update Winter')).not.toBeInTheDocument();

	await winter.click();
	await screen.getByRole('combobox', { name: 'Finish' }).selectOptions('sheen');
	await button('Update Winter').click();
	await expect.element(winter).toBeChecked();
	expect(saves).toEqual([
		{
			rkey: '3jzfcijpj2z2a',
			cid: 'first',
			name: 'Winter',
			theme: { preset: 'vellum', primary: '#335577', finish: 'sheen' }
		}
	]);
});

// A second key after a lost reply would leave two copies. Enter must not submit the World form.
it('saves a named theme once, even after a lost reply', async () => {
	const submitted = vi.fn((event: Event) => event.preventDefault());
	document.addEventListener('submit', submitted);
	outcomes = [Response.error()];

	const screen = await render(ThemeEditor, {
		theme: { preset: 'neon', primary: '#22aa66' },
		name: 'Harbour',
		actor
	});

	await screen.getByRole('button', { name: 'Save as new theme' }).click();
	const name = screen.getByRole('textbox', { name: 'Theme name' });
	await name.fill('Reef');
	name
		.element()
		.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/couldn’t confirm/);
	await screen.getByRole('button', { name: 'Save theme' }).click();
	await expect.element(screen.getByRole('radio', { name: 'Reef' })).toBeChecked();
	expect(saves).toHaveLength(2);
	expect(saves[1]).toEqual(saves[0]);
	expect(saves[0]?.cid).toBeUndefined();
	expect(submitted).not.toHaveBeenCalled();
	document.removeEventListener('submit', submitted);
});
