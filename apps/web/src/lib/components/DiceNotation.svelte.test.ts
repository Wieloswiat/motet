import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import { replies } from '../../../test/member-requests.js';
import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
import { storePostAttempt } from '#lib/member-play/post.js';
import SceneTools from '#lib/scene-tools/SceneTools.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const selection = crypto.randomUUID();

afterEach(() => {
	vi.unstubAllGlobals();
	storePostAttempt(actor, null);
});

// The picker lives inside the post form. Enter must never publish an old
// selection, confirm an IME candidate as a roll, or send an extra request.
it('applies only the previewed dice and posts them only on a separate send', async () => {
	await page.viewport(360, 800);
	const requests = replies(Response.json({ status: 'prepared' }));
	const view = await render(MemberPostControls, { actor, selection });
	const button = (name: string) => view.getByRole('button', { name, exact: true });
	const field = view.getByRole('textbox', { name: 'Dice notation' });
	const body = 'She tries the lock.';
	await view.getByRole('textbox', { name: 'Write a post' }).fill(body);
	await button('Add roll').click();
	await view.getByRole('spinbutton', { name: 'Modifier' }).fill('-7');
	await button('Type dice').click();
	await expect.element(field).toHaveFocus();
	await field.fill('d6 + d8');
	await userEvent.keyboard('{Enter}');
	await expect.element(button('Apply dice')).toBeDisabled();
	await field.fill('2d8');
	await userEvent.keyboard('{Escape}');
	await expect.element(button('Type dice')).toHaveFocus();
	await button('Type dice').click();
	await expect.element(field).toHaveValue('1d20-7');
	const expression = 'd37 + d37 - 1 + 3';
	await field.fill(expression);
	field.element().dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
	await expect.element(button('Apply dice')).toBeDisabled();
	field.element().dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
	field
		.element()
		.dispatchEvent(
			new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true })
		);
	const dialog = view.getByRole('dialog', { name: 'Type dice' });
	await expect.element(dialog.getByRole('status')).toHaveTextContent('2d37+2');
	const panel = dialog.element();
	expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth);
	await userEvent.keyboard('{Control>}{Enter}{/Control}');
	await expect.element(view.getByRole('spinbutton', { name: 'Sides' })).toHaveValue(37);
	expect(requests).toEqual([]);
	await button('Post').click();
	await expect
		.poll(() => requests)
		.toEqual([
			{
				action: 'send',
				attempt: expect.any(String),
				selection,
				body,
				register: 'in-character',
				roll: { count: 2, sides: 37, modifier: 2 }
			}
		]);
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(expression);
});

// Applying a preview must not itself ask the cast player, or carry the
// expression instead of the exact request through the revision check.
it('keeps a percentile preview local until the GM requests that roll', async () => {
	const target = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const revision = '3jzfcijpj2z2b';
	const sceneCid = 'bafyreiglv5cw6xnmdk4m7gjp2fwg7t4spc6qfzy3tss7r6s6cmqj2zvy3u';
	const id = selection;

	const status = {
		actor,
		id,
		revision,
		sceneCid,
		canAssign: false,
		canAsk: true,
		players: [target],
		grants: [],
		prompts: []
	};

	const filters = {
		revision: '1',
		words: [],
		muted: [],
		blocked: [],
		content: 'warn',
		spoilers: 'warn'
	};

	const requests = replies(Response.json(status), Response.json(filters), Response.error());

	const view = await render(SceneTools, {
		actor,
		id,
		managementOnly: true,
		playerName: () => '@birch.test'
	});

	await view.getByRole('button', { name: 'NPCs and roll requests' }).click();
	await view.getByRole('combobox', { name: 'Cast player' }).selectOptions(target);
	await view.getByRole('button', { name: 'Type requested dice' }).click();
	await view.getByRole('textbox', { name: 'Dice notation' }).fill('d% + d100 - 8 + 4');
	await view.getByRole('button', { name: 'Apply dice' }).click();
	await expect.element(view.getByLabelText('Sides per die')).toHaveValue('100');
	expect(requests).toHaveLength(2);
	await view.getByRole('button', { name: 'Request roll' }).click();
	await expect
		.poll(() => requests[2])
		.toEqual({
			actor,
			id,
			revision,
			sceneCid,
			action: 'ask',
			op: expect.any(String),
			target,
			roll: { count: 2, sides: 100, modifier: -4 }
		});
});
