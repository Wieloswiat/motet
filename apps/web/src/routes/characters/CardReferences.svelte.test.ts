import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import CharacterForm from './CharacterForm.svelte';
import CardActions from './[rkey]/CardActions.svelte';
import CardFields from './CardFields.svelte';

const player = { did: 'did:web:alice.example', handle: 'alice.example' };
const world = 'did:web:port.example';
const author = 'did:web:bill.example';
const rkey = '3mbw7n5hz2222';
const uri = `at://${author}/at.motet.pilot.character/${rkey}`;
const cardPath = `/w/did%3Aweb%3Aport.example/characters/did%3Aweb%3Abill.example/${rkey}`;
const playerPath = '/profile/did%3Aweb%3Abill.example';
const pagePath = `/w/did%3Aweb%3Aport.example/lore?page=${rkey}`;

function directory() {
	return Response.json({ characters: [{ author, card: { uri, rkey, name: 'Sailor' } }] });
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// A lookup seeded with the selection would send an application draft to public search.
// A name-only replacement would lose both the alias and the selected World card.
it('links the selected relationship without searching the draft or moving the caret past punctuation', async () => {
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(url + (init.body ?? ''));

		return directory();
	});

	const view = await render(CharacterForm, {
		props: { player, worldName: 'Port', context: { world } }
	});

	await view.getByRole('textbox', { name: 'Name' }).fill('Robin');
	const text = view.getByRole('textbox', { name: 'Relationships' });
	const before = '⚓ Crew: ';
	const alias = 'secret [captain]';
	await text.fill(`${before}${alias}.`);
	const editor = text.element();

	if (!(editor instanceof HTMLTextAreaElement)) throw new Error('No relationship editor');
	editor.setSelectionRange(before.length, before.length + alias.length);
	expect(requests).toEqual([]);
	await view.getByRole('button', { name: 'Insert link in Relationships' }).click();
	await view.getByRole('option', { name: /Sailor/ }).click();
	const source = `${before}[secret \\[captain\\]](${cardPath}).`;
	await expect.element(text).toHaveValue(source);
	await expect.element(text).toHaveFocus();
	expect(editor.selectionStart).toBe(source.length - 1);
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await view.getByRole('button', { name: 'Relationships' }).click();
	await expect.element(view.getByRole('link', { name: alias })).toHaveAttribute('href', cardPath);
	await expect.element(view.getByRole('article')).not.toHaveTextContent(cardPath);
	await view.getByRole('button', { name: 'Back to fields' }).click();
	await expect.element(text).toHaveValue(source);
	expect(requests.join(' ')).not.toMatch(/secret|Robin|captain/);
});

// Replacing words inside a saved label would leave two raw addresses instead of two links.
it('refuses to insert inside an existing link without disturbing the original selection', async () => {
	vi.stubGlobal('fetch', async () => directory());

	const view = await render(CharacterForm, {
		props: { player, worldName: 'Port', context: { world } }
	});

	const summary = view.getByRole('textbox', { name: /Summary/ });
	const source = `[Bill](${playerPath})`;
	await summary.fill(source);
	const editor = summary.element();

	if (!(editor instanceof HTMLTextAreaElement)) throw new Error('No summary editor');
	editor.setSelectionRange(1, 5);
	await view.getByRole('button', { name: 'Insert link in Summary' }).click();
	await view.getByRole('option', { name: /Sailor/ }).click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	await expect.element(summary).toHaveValue(source);
	expect(editor.value.slice(editor.selectionStart, editor.selectionEnd)).toBe('Bill');
});

// UTF-16 counts miss this overflow across answers even when every individual reply fits.
it('preserves custom prose when a link exceeds the shared budget and previews the link once it fits', async () => {
	vi.stubGlobal('fetch', async (url: string) =>
		url.includes('.getLore')
			? Response.json({ pages: [{ page: rkey, title: 'Pier' }] })
			: directory()
	);

	const sheetFields = ['Start', 'Middle', 'End'].map((label) => ({
		id: label.toLowerCase(),
		kind: 'long',
		label,
		required: false
	}));

	const view = await render(CharacterForm, {
		props: { player, worldName: 'Port', context: { world }, sheetFields }
	});

	await view.getByRole('textbox', { name: 'Name' }).fill('Robin');
	await view.getByRole('textbox', { name: /Start/ }).fill('海'.repeat(1365));
	const middle = view.getByRole('textbox', { name: /Middle/ });
	await middle.fill('海'.repeat(1363));
	const end = view.getByRole('textbox', { name: /End/ });
	await end.fill('Left ');

	async function choosePier() {
		await view.getByRole('button', { name: 'Insert link in End' }).click();
		await view.getByRole('button', { name: 'Lore' }).click();
		await view.getByRole('option', { name: /Pier/ }).click();
	}

	await choosePier();
	await expect.element(end).toHaveValue('Left ');
	await expect.element(view.getByRole('alert')).toBeVisible();
	await middle.fill('A ship');
	await choosePier();
	await expect.element(end).toHaveValue(`Left [Pier](${pagePath})`);
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await expect.element(view.getByRole('link', { name: 'Pier' })).toHaveAttribute('href', pagePath);
});

// A profile check can finish after the account changes, while an unsaved edit is still mounted.
it('ignores a late profile selection after the owner loses this tab', async () => {
	const late = Promise.withResolvers<Response>();
	const profile = { author, title: 'Bill', uri: `at://${author}/at.motet.pilot.profile/self` };
	vi.stubGlobal('fetch', async (url: string) => {
		if (url.includes('.getPublicProfile')) return late.promise;

		if (url.includes('kind=people')) return Response.json({ hits: [profile] });

		return directory();
	});

	const card = {
		uri: `at://${player.did}/at.motet.pilot.character/${rkey}`,
		rkey,
		cid: 'v1',
		createdAt: '2026-03-01T12:15:00Z',
		name: 'Robin',
		summary: `[Bill](${playerPath})`
	};

	const view = await render(CardActions, { player, card });
	await expect
		.element(view.getByRole('link', { name: 'Bill' }))
		.toHaveAttribute('href', playerPath);
	await view.getByRole('button', { name: 'Edit card' }).click();
	const summary = view.getByRole('textbox', { name: /Summary/ });
	await summary.fill('Retain these edits.');
	await view.getByRole('button', { name: 'Insert link in Summary' }).click();
	await view.getByRole('button', { name: 'Players' }).click();
	await view.getByRole('combobox').fill('bill');
	await view.getByRole('option', { name: /Bill/ }).click();
	await expect.element(view.getByRole('status')).toHaveTextContent('Checking profile');
	window.dispatchEvent(new Event('motet:stale-account'));
	late.resolve(Response.json({ profile: { author, displayName: 'Bill', cid: 'v1' } }));
	await expect.element(view.getByRole('button', { name: 'Insert link in Summary' })).toBeDisabled();
	await expect.element(summary).toHaveValue('Retain these edits.');
});

// A public-looking path in members-only prose must not mount search or activate a reader link.
it('keeps private summaries and relationships literal even with public editor props', async () => {
	const request = vi.fn();
	vi.stubGlobal('fetch', request);
	const summary = `[Bill](${playerPath})`;
	const relationships = `[Sailor](${cardPath})`;

	const view = await render(CardFields, {
		player,
		name: 'Robin',
		summary,
		sheet: { relationships },
		locked: false,
		membersOnly: true,
		publicReferences: true,
		world
	});

	await expect.element(view.getByRole('button', { name: /Insert link/ })).not.toBeInTheDocument();
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await expect.element(view.getByText(summary)).toBeVisible();
	await expect.element(view.getByRole('link')).not.toBeInTheDocument();
	await view.getByRole('button', { name: 'Relationships' }).click();
	await expect.element(view.getByText(relationships)).toBeVisible();
	await expect.element(view.getByRole('link')).not.toBeInTheDocument();
	expect(request).not.toHaveBeenCalled();
});
