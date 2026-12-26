import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../../app.css';
import { replies } from '../../../../test/member-requests.js';
import CardActions from './CardActions.svelte';

const player = { did: 'did:plc:abcdefghijklmnopqrstuvwx', handle: 'player.test' };

const card = {
	uri: `at://${player.did}/at.motet.pilot.character/3jzfcijpj2z2a`,
	rkey: '3jzfcijpj2z2a',
	cid: 'bafy-first',
	createdAt: '2026-03-01T12:15:00Z',
	name: 'Tern',
	summary: 'First mate'
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A dismiss button that submits, or a single-click delete, would silently change a public record.
it('closes an unchanged edit or backs out of deletion without prompting or publishing', async () => {
	const request = vi.fn();
	const prompt = vi.fn(() => false);
	vi.stubGlobal('fetch', request);
	vi.stubGlobal('confirm', prompt);
	const view = await render(CardActions, { player, card });
	const edit = view.getByRole('button', { name: 'Edit card' });
	await edit.click();
	await view.getByRole('button', { name: 'Close editor' }).click();
	await view.getByRole('button', { name: 'Delete card' }).click();
	await view.getByRole('button', { name: 'Keep card' }).click();
	await expect.element(edit).toBeVisible();
	expect(prompt).not.toHaveBeenCalled();
	expect(request).not.toHaveBeenCalled();
});

// Mistaking the editor's dismiss action for the link picker's Cancel could lose the whole sheet.
it('keeps unsaved text through picker cancellation and discards it only after confirmation', async () => {
	const prompt = vi.fn(() => false);
	vi.stubGlobal('confirm', prompt);
	const methods: string[] = [];
	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		methods.push(init.method ?? 'GET');

		return Response.json({ hits: [] });
	});
	const view = await render(CardActions, { player, card });
	const edit = view.getByRole('button', { name: 'Edit card' });
	const summary = view.getByRole('textbox', { name: 'Summary (optional)' });
	const insert = view.getByRole('button', { name: 'Insert link in Summary' });
	const discard = view.getByRole('button', { name: 'Discard changes' });
	await edit.click();
	await summary.fill('Private notes');
	await insert.click();
	await view.getByRole('button', { name: 'Cancel' }).click();
	await expect.element(summary).toHaveFocus();
	await expect.element(summary).toHaveValue('Private notes');
	expect(prompt).not.toHaveBeenCalled();

	await insert.click();
	const search = view.getByRole('combobox');
	await search.fill('Sailor');
	await discard.click();
	await expect.element(search).toHaveValue('Sailor');
	await expect.element(summary).toHaveValue('Private notes');
	prompt.mockReturnValue(true);
	await discard.click();
	await edit.click();
	await expect.element(summary).toHaveValue(card.summary);
	await expect.element(search).not.toBeInTheDocument();
	expect(methods).not.toContain('POST');
});

// Do not lose edits to an account switch, or block the switch after reverting them.
it('protects only unsaved changes to an existing character', async () => {
	vi.stubGlobal('confirm', () => false);
	const view = await render(CardActions, { player, card });
	await view.getByRole('button', { name: 'Edit card' }).click();
	const name = view.getByRole('textbox', { name: 'Name' });

	const switchAccount = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	await name.fill('Sparrow');
	expect(switchAccount()).toBe(false);
	await expect.element(name).toHaveValue('Sparrow');
	await name.fill(card.name);
	expect(switchAccount()).toBe(true);
	await view.getByRole('textbox', { name: 'Traits' }).fill('Seafaring');
	expect(switchAccount()).toBe(false);
});

// An expired account grant can block any card change, not just a portrait upload.
// A cancelled permission update must leave the unsaved edit and its version intact.
it.each(['edit', 'delete'])(
	'offers account renewal after a refused %s without a portrait',
	async (mode) => {
		const requests = replies(Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }));
		vi.stubGlobal('confirm', () => false);
		const view = await render(CardActions, { player, card });
		const edit = mode === 'edit';
		await view.getByRole('button', { name: edit ? 'Edit card' : 'Delete card' }).click();
		const name = view.getByRole('textbox', { name: 'Name' });

		if (edit) await name.fill('Swallow');

		const submit = view.getByRole('button', {
			name: edit ? 'Publish changes' : 'Confirm deletion'
		});

		await submit.click();
		const renew = view.getByRole('button', { name: 'Update permissions' });
		await expect.element(renew).toBeVisible();
		await expect
			.element(view.getByRole('alert'))
			.toHaveTextContent(
				edit ? /copy your edits.*account permissions/i : /account permissions.*delete/i
			);

		if (edit) {
			await renew.click();
			await view.getByRole('button', { name: 'Discard changes' }).click();
			await expect.element(name).toHaveValue('Swallow');
		}

		expect(requests).toHaveLength(1);
		await submit.click();
		await expect.element(view.getByRole('alert')).toHaveTextContent(/Could not confirm/);
		expect(requests).toHaveLength(2);
		expect(requests[1]).toEqual(requests[0]);
	}
);

// Retrying against the latest CID would replace the other tab's text without showing it first.
it('publishes only the reviewed version and keeps unsaved text after a conflict', async () => {
	const sent: string[] = [];
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		sent.push(String(init.body));

		return Promise.resolve(Response.json({ error: 'CharacterConflict' }, { status: 409 }));
	});
	const view = await render(CardActions, { player, card });
	await view.getByRole('button', { name: 'Edit card' }).click();
	const summary = view.getByRole('textbox', { name: 'Summary (optional)' });
	await userEvent.fill(summary, 'Navigator');
	const publish = view.getByRole('button', { name: 'Publish changes' });
	await publish.click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	await expect.element(summary).toHaveValue('Navigator');
	await expect.element(publish).not.toBeInTheDocument();
	expect(sent.map((body) => JSON.parse(body))).toEqual([
		{ author: player.did, rkey: card.rkey, cid: card.cid, name: card.name, summary: 'Navigator' }
	]);
});

// A partial sheet would erase the other fields, while omitting it would silently keep a cleared trait.
it('clearing one public fact preserves the author’s other facts on the reviewed version', async () => {
	const sent: string[] = [];
	vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
		sent.push(String(init.body));

		return Promise.reject(new TypeError('response lost'));
	});

	const view = await render(CardActions, {
		player,
		card: { ...card, sheet: { traits: 'Seafaring', affiliation: 'West Quay' } }
	});

	await view.getByRole('button', { name: 'Edit card' }).click();
	await view.getByRole('textbox', { name: 'Traits' }).fill('');
	await view.getByRole('button', { name: 'Publish changes' }).click();
	await expect.element(view.getByRole('alert')).toBeVisible();
	expect(sent.map((body) => JSON.parse(body))).toEqual([
		{
			author: player.did,
			rkey: card.rkey,
			cid: card.cid,
			name: card.name,
			summary: card.summary,
			sheet: { affiliation: 'West Quay' }
		}
	]);
});

// Treating an empty file input as removal would erase a portrait during a text-only edit.
it.each([true, false])(
	'keeps a portrait (displayable: %s) unless removal is explicit, even after undo',
	async (hasPortrait) => {
		const sent: string[] = [];
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			if (init.method === 'POST') sent.push(String(init.body));

			return Promise.reject(new TypeError('not sent'));
		});
		const view = await render(CardActions, { player, card: { ...card, hasPortrait } });
		await view.getByRole('button', { name: 'Edit card' }).click();

		if (!hasPortrait) {
			await expect.element(view.getByText(/can’t display this portrait/)).toBeVisible();
		}

		const remove = view.getByRole('button', { name: 'Remove portrait' });
		await remove.click();
		await view.getByRole('button', { name: 'Restore portrait' }).click();
		await view.getByRole('textbox', { name: 'Name' }).fill('Swallow');
		const publish = view.getByRole('button', { name: 'Publish changes' });
		await publish.click();
		await expect.element(view.getByRole('alert')).toBeVisible();
		await remove.click();
		await publish.click();

		const edit = {
			author: player.did,
			rkey: card.rkey,
			cid: card.cid,
			name: 'Swallow',
			summary: card.summary
		};

		expect(sent.map((body) => JSON.parse(body))).toEqual([edit, { ...edit, removePortrait: true }]);
	}
);

// A name-only comparison could confirm the wrong template. Saving just the edited answer
// would instead discard the backstory and the remaining choice on that sheet.
it('validates, previews and publishes all retained answers under their original labels', async () => {
	const fields = [
		{
			id: 'trait',
			kind: 'choice',
			label: 'Trades',
			options: ['Tailor', 'Sailor'],
			multiple: true,
			required: true
		},
		{ id: 'story', kind: 'long', label: 'At sea', limit: 2, required: true },
		{ id: 'years', kind: 'number', label: 'Voyages', required: false }
	];

	const answers = [
		{ id: 'story', value: ['Swam ashore'] },
		{ id: 'years', value: ['2'] },
		{ id: 'trait', value: ['Sailor', 'Tailor'] }
	];

	const retained = [answers[0], { id: 'trait', value: ['Tailor'] }];
	const other = fields.with(1, { ...fields[1], label: 'On land' });
	const requests = replies(Response.json({ ...card, sheet: { fields: other, answers: retained } }));
	const view = await render(CardActions, { player, card: { ...card, sheet: { fields, answers } } });
	await expect.element(view.getByRole('heading', { name: 'At sea' })).toBeVisible();
	await view.getByRole('button', { name: 'Edit card' }).click();
	await expect.element(view.getByRole('textbox', { name: 'Traits' })).not.toBeInTheDocument();
	const voyages = view.getByRole('textbox', { name: 'Voyages' });
	const publish = view.getByRole('button', { name: 'Publish changes' });
	await voyages.fill('2e3');
	await publish.click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/Voyages.*whole number/);
	await voyages.fill('');
	await view.getByRole('checkbox', { name: 'Sailor' }).click();
	await view.getByRole('button', { name: 'Preview sheet' }).click();
	await expect.element(view.getByText('Tailor')).toBeVisible();
	await expect.element(view.getByText('Swam ashore')).toBeVisible();
	await expect.element(view.getByText('Voyages')).not.toBeInTheDocument();
	expect(requests).toHaveLength(0);
	await publish.click();
	await expect.element(view.getByRole('alert')).toHaveTextContent(/Could not confirm/);
	expect(requests).toMatchObject([{ sheet: { fields, answers: retained } }]);
});
