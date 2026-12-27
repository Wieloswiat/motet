import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { storePostAttempt } from '#lib/member-play/post.js';
import '../../../app.css';
import MemberPage from './+page.svelte';
import type { PageProps } from './$types';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const author = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const id = crypto.randomUUID();

const props: PageProps = {
	params: {},
	form: null,
	data: {
		canManageInvites: false,
		playerDomain: null,
		memberPlayEnabled: true,
		session: { did: actor, handle: 'reader.example.test' },
		memberPlay: 'available',
		pending: { id, purpose: 'post', status: 'ready' },
		postingAvailable: true,
		draftAvailable: true,
		progressAvailable: true
	}
};

function scene(body: string, archived = false) {
	return Response.json({
		title: 'The crossing',
		archived: archived || undefined,
		places: [{ kind: 'post', author, body, register: 'in-character', place: { epoch: 1, seq: 0 } }]
	});
}

function respond(...pages: (Response | Promise<Response>)[]) {
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (input: string) => {
		requests.push(input);

		if (input === '/oauth/players') return Response.json([]);

		if (input.endsWith('readMemberScene')) return pages.shift() ?? Response.error();

		if (input.endsWith('memberProgress')) return Response.json({ id });

		if (input.endsWith('moderationSafety'))
			return Response.json({
				revision: 'first',
				content: 'show',
				spoilers: 'warn',
				words: [],
				muted: [],
				blocked: []
			});

		return Response.error();
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
	storePostAttempt(actor, null);
});

// Quoting the raw record or using the public editor could copy markup, send a
// lookup, or leave another account the draft and the scene it came from.
it('quotes visible words into the active private editor without saving, sending or marking read', async () => {
	await page.viewport(390, 844);
	const requests = respond(scene('Keep the _lantern_ lit.'));
	const screen = await render(MemberPage, props);
	await screen.getByRole('button', { name: 'View scene' }).click();
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const quote = screen.getByRole('button', { name: 'Quote', exact: true });
	await editor.fill('I will.');
	await expect.element(quote).toBeVisible();
	const before = requests.length;
	quote.element().focus();
	await userEvent.keyboard('{Enter}');
	await expect.element(editor).toHaveFocus();
	await expect.element(editor).toHaveValue('“Keep the lantern lit.”\n\nI will.');
	expect(requests).toHaveLength(before);
	const saved = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

	for (const value of ['lantern', 'I will.', id, author]) expect(saved).not.toContain(value);

	await screen.rerender({
		data: { ...props.data, session: { did: author, handle: 'other.example.test' } }
	});
	await expect.element(quote).not.toBeInTheDocument();
	await expect.element(editor).not.toBeInTheDocument();
	expect(document.body.textContent).not.toContain('lantern');
});

// An old page can stay visible during refresh, even when the new page will
// withdraw posting. No action may write into the paused text.
it('removes Quote while rechecking access and after an archive', async () => {
	const refresh = Promise.withResolvers<Response>();
	respond(scene('First light'), refresh.promise);
	const screen = await render(MemberPage, props);
	await screen.getByRole('button', { name: 'View scene' }).click();
	const quote = screen.getByRole('button', { name: 'Quote', exact: true });
	await expect.element(quote).toBeVisible();
	await screen.getByRole('button', { name: 'Refresh' }).click();
	await expect.element(quote).not.toBeInTheDocument();
	refresh.resolve(scene('Last light', true));
	await expect.element(screen.getByText('Last light')).toBeVisible();
	await expect.element(quote).not.toBeInTheDocument();
});

// Reading consent or a tab's pending send does not grant an editable post.
it.each(['read', 'post'] as const)(
	'requires a ready editor even with a %s choice',
	async (purpose) => {
		if (purpose === 'post') storePostAttempt(actor, crypto.randomUUID());
		respond(scene('Still on the water'));

		const screen = await render(MemberPage, {
			...props,
			data: { ...props.data, pending: { id, purpose, status: 'ready' } }
		});

		await screen.getByRole('button', { name: 'View scene' }).click();
		await expect.element(screen.getByText('Still on the water')).toBeVisible();
		await expect
			.element(screen.getByRole('button', { name: 'Quote', exact: true }))
			.not.toBeInTheDocument();
	}
);
