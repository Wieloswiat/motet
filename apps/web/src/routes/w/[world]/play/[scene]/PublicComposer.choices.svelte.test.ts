import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import type { at_motet_pilot_createpost as posts } from '@motet/lexicons';
import { notifyAccounts } from '#lib/components/accounts.js';
import { nextTid } from '#lib/tid.js';
import '../../../../../app.css';
import PublicComposer from './PublicComposer.svelte';
import { changeDraft, draftKey, readDraft, UnreadableDraft } from './public-draft.js';

const destination = { author: 'did:web:alice.test', world: 'did:web:harbour.test', scene: 'pier' };
const bob = 'did:web:bob.test';

const filters = {
	revision: '1',
	words: [],
	muted: [],
	blocked: [],
	content: 'warn',
	spoilers: 'warn'
};

const body = 'She marked the island on the chart.';
const alt = 'Blue ink on a chart of the bay';

const npc = {
	author: bob,
	card: nextTid(),
	name: 'Pilot',
	controller: destination.author,
	grant: nextTid(),
	cid: 'bafy-pilot'
};

const prompt = {
	prompt: nextTid(),
	target: destination.author,
	roll: { count: 1, sides: 20, modifier: 0 }
};

const status = {
	actor: destination.author,
	world: destination.world,
	scene: destination.scene,
	sceneCid: 'bafy-pier',
	revision: nextTid(),
	canAssign: false,
	canAsk: false,
	grants: [npc],
	prompts: [prompt]
};

async function compose(firstReply?: (admitted: () => void, denied: () => void) => Promise<void>) {
	const posted: posts.CreatePostInput[] = [];
	const session = vi.fn(async () => Response.json({ did: destination.author }));
	vi.stubGlobal('fetch', session);

	const screen = await render(PublicComposer, {
		...destination,
		closed: false,
		blocked: false,
		exactPublicEdits: true,
		mentionCast: [destination.author, bob],
		mentionName: () => 'Bob',
		filters,
		onpost: async (
			post: posts.CreatePostInput,
			admitted: () => void,
			_unsent: () => void,
			denied: () => void
		) => {
			posted.push(JSON.parse(JSON.stringify(post)));

			if (posted.length === 1) await firstReply?.(admitted, denied);
			else admitted();
		}
	});

	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const submit = screen.getByRole('button', { name: 'Post', exact: true });
	const picker = screen.getByLabelText('Attach images');
	const description = screen.getByRole('textbox', { name: 'Describe image 1' });
	const player = screen.getByRole('checkbox', { name: /Bob/ });

	async function choose() {
		await screen.getByText('Mention players').click();
		await player.click();
		const canvas = new OffscreenCanvas(8, 8);
		canvas.getContext('2d')?.fillRect(0, 0, 4, 4);
		await picker.upload(
			new File([await canvas.convertToBlob()], 'chart.png', { type: 'image/png' })
		);
		await expect.element(description).toHaveFocus();
		await expect.element(submit).toBeDisabled();
		await description.fill(alt);
		await expect.element(submit).toBeEnabled();
	}

	return { screen, session, editor, submit, picker, description, player, choose, posted };
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	localStorage.clear();
});

// A saved text key cannot also identify the illustrated post. A fresh key on the
// second send could publish it twice after the first response was lost.
it('retries the reviewed photo and recipient exactly without storing either in a draft', async () => {
	await page.viewport(390, 844);
	const { screen, editor, submit, description, player, choose, posted } = await compose();
	await editor.fill(body);
	await choose();
	const preview = screen.getByRole('img', { name: 'Preview 1' }).element();
	const jpeg = preview.getAttribute('src')?.split(',')[1];
	expect(jpeg).toBeTruthy();
	expect(screen.container.scrollWidth).toBeLessThanOrEqual(screen.container.clientWidth);
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.poll(() => readDraft(destination)?.draft.body).toBe(body);
	const saved = readDraft(destination);
	expect(saved?.raw).not.toContain(alt);
	expect(saved?.raw).not.toContain(bob);
	expect(saved?.raw).not.toContain(jpeg);
	await submit.click();
	await expect.poll(() => posted.length).toBe(1);
	expect(posted[0]).toMatchObject({
		...destination,
		body,
		images: [{ jpeg, alt }],
		mentions: [bob]
	});
	expect(posted[0].op).not.toBe(saved?.draft.op);
	await expect.element(description).toHaveValue(alt);
	await expect.element(player).toBeChecked();
	await submit.click();
	await expect.poll(() => posted).toEqual([posted[0], posted[0]]);
	await expect.element(editor).toHaveValue('');
	await expect.element(description).not.toBeInTheDocument();
	await expect.element(player).not.toBeChecked();
	await expect.poll(() => readDraft(destination)).toBeNull();
});

// The photo count is unchanged; counting alone would reuse the first operation
// and either lose the corrected caption or conflict with an earlier publication.
it('requires an explicit new post when only the description changes after a lost reply', async () => {
	const { screen, editor, submit, description, choose, posted } = await compose();
	await editor.fill(body);
	await choose();
	await submit.click();
	await expect.element(description).toBeEnabled();
	const corrected = 'Green ink';
	await description.fill(corrected);
	await expect.element(submit).toBeDisabled();
	await screen.getByRole('button', { name: 'Prepare a different post' }).click();
	await submit.click();
	await expect.poll(() => posted.length).toBe(2);
	expect(posted[1].op).not.toBe(posted[0].op);
	expect(posted[1].images?.[0]).toEqual({ jpeg: posted[0].images?.[0].jpeg, alt: corrected });
});

// An unchanged body can still be a different post. Adding a recipient must
// not accidentally publish a second copy after a lost response.
it('requires a new post to add a recipient to an unresolved prose-only send', async () => {
	const { screen, editor, submit, player, posted } = await compose();
	await editor.fill(body);
	await submit.click();
	await expect.poll(() => posted.length).toBe(1);
	await screen.getByText('Mention players').click();
	await player.click();
	await expect.element(submit).toBeDisabled();
	await screen.getByRole('button', { name: 'Prepare a different post' }).click();
	await submit.click();
	await expect.poll(() => posted.length).toBe(2);
	expect(posted[1].op).not.toBe(posted[0].op);
	expect(posted[1].mentions).toEqual([bob]);
	expect(posted[1]).not.toHaveProperty('images');
});

// The account check yields to other tabs. Neither capturing stale choices before
// that wait nor constructing a partial post afterwards is safe.
it.each(['account', 'filter', 'host', 'scene'])(
	'cancels the send rather than dropping choices when the %s changes during verification',
	async (change) => {
		const { screen, session, editor, submit, description, player, choose, posted } =
			await compose();

		await editor.fill(body);
		await choose();
		const pending = Promise.withResolvers<Response>();
		session.mockReturnValueOnce(pending.promise);
		await submit.click();
		await expect.element(screen.getByRole('button', { name: 'Posting…' })).toBeVisible();

		if (change === 'filter') await screen.rerender({ filters: { ...filters, muted: [bob] } });
		else if (change === 'host') await screen.rerender({ exactPublicEdits: false });
		else if (change === 'scene') await screen.rerender({ scene: 'quay' });
		else window.dispatchEvent(new Event('motet:stale-account'));

		await expect.element(player).not.toBeInTheDocument();

		if (change !== 'filter') await expect.element(description).not.toBeInTheDocument();
		pending.resolve(Response.json({ did: destination.author }));

		if (change === 'scene') await expect.element(editor).not.toBeInTheDocument();
		else {
			await expect.element(editor).toBeEnabled();
			await expect.element(editor).toHaveValue(body);
			await expect.element(submit).toBeDisabled();
		}

		if (change === 'account') {
			notifyAccounts([{ did: destination.author, handle: 'alice.test' }]);
			await screen.getByText('Mention players').click();
			await expect.element(player).not.toBeChecked();
			await expect.element(description).not.toBeInTheDocument();
		}

		expect(posted).toEqual([]);
	}
);

// Even a successful reply must not erase the editor under a different account.
// A lost reply followed by a closure or hidden tab cannot turn into a text-only retry.
it.each(['account', 'closure', 'hide'])(
	'keeps the prose but not the choices after %s interrupts a send',
	async (change) => {
		const release = Promise.withResolvers<void>();

		const { screen, editor, submit, description, choose, posted } = await compose(
			async (admitted) => {
				await release.promise;

				if (change === 'account') admitted();
			}
		);

		await editor.fill(body);
		await choose();
		await submit.click();
		await expect.poll(() => posted.length).toBe(1);

		if (change === 'closure') {
			await screen.rerender({ closed: true });
			await expect.element(screen.getByText(body)).toBeVisible();
		} else if (change === 'hide') {
			const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
			document.dispatchEvent(new Event('visibilitychange'));
			hidden.mockRestore();
		} else notifyAccounts([{ did: bob, handle: 'bob.test' }]);
		await expect.element(description).not.toBeInTheDocument();
		release.resolve();
		await screen.rerender({ closed: false });
		notifyAccounts([{ did: destination.author, handle: 'alice.test' }]);
		await expect.element(editor).toBeEnabled();
		await expect.element(editor).toHaveValue(body);
		await expect.element(submit).toBeDisabled();
		await expect.element(screen.getByText(/earlier post may already be public/)).toBeVisible();
	}
);

// Restoring the post body must not silently restore a notification or upload an
// old file. A host without support can still accept the original text-only draft.
it('resumes only the saved prose after leaving the tab, including on an older host', async () => {
	const first = await compose();
	await first.editor.fill(body);
	await first.choose();
	await first.screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.poll(() => readDraft(destination)?.draft.body).toBe(body);
	const saved = readDraft(destination);
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	await expect.element(first.description).not.toBeInTheDocument();
	await expect.element(first.player).not.toBeInTheDocument();
	await expect.element(first.submit).toBeDisabled();
	await first.screen.unmount();
	hidden.mockRestore();
	const next = await compose();
	await next.screen.rerender({ exactPublicEdits: false });
	await expect.element(next.picker).not.toBeInTheDocument();
	await next.screen.getByRole('button', { name: 'Resume draft' }).click();
	await next.submit.click();
	await expect.poll(() => next.posted).toEqual([{ ...destination, ...saved?.draft }]);
});

// An NPC replaces even a mandatory assigned speaker. Saving neither it nor the
// requested dice must not turn a lost reply into a retry of the plain draft.
it('retries the selected NPC and roll request under one key after a lost reply', async () => {
	const { screen, session, editor, submit, posted } = await compose();
	const author = destination.author;
	const uri = `at://${author}/at.motet.pilot.character/${nextTid()}`;
	await screen.rerender({ characters: [{ name: 'Sailor', author, uri }] });
	const speaker = screen.getByRole('combobox', { name: 'Character', exact: true });
	await expect.element(speaker).toHaveValue(uri);
	await editor.fill(body);
	await screen.getByRole('button', { name: 'Add roll' }).click();
	await screen.getByRole('spinbutton', { name: 'Dice count' }).fill('3');
	expect(session).not.toHaveBeenCalled();
	session.mockResolvedValueOnce(Response.json(status));
	await screen.getByRole('button', { name: 'NPCs and roll requests' }).click();
	await screen.getByRole('button', { name: 'Use NPC: Pilot' }).click();
	await screen.getByRole('button', { name: 'Use roll: 1d20' }).click();
	await expect.element(screen.getByText('NPC · Pilot')).toBeVisible();
	await expect.element(speaker).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('spinbutton', { name: 'Dice count' }))
		.not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Save draft' }).click();
	await expect.poll(() => readDraft(destination)?.draft.body).toBe(body);
	const saved = readDraft(destination);
	expect(saved?.draft.character).toBeUndefined();
	expect(saved?.draft.roll).toBeUndefined();
	expect(saved?.raw).not.toContain(npc.name);
	expect(saved?.raw).not.toContain(prompt.prompt);
	await submit.click();
	await expect.poll(() => posted.length).toBe(1);
	expect(posted[0]).toEqual({
		...destination,
		op: expect.any(String),
		register: 'in-character',
		body,
		npc,
		roll: prompt.roll,
		rollPrompt: prompt.prompt
	});
	expect(posted[0].op).not.toBe(saved?.draft.op);
	await submit.click();
	await expect.poll(() => posted).toEqual([posted[0], posted[0]]);
	await expect.element(editor).toHaveValue('');
	await expect.element(speaker).toHaveValue(uri);
	await expect.element(screen.getByRole('button', { name: 'Add roll' })).toBeVisible();
	await expect.poll(() => readDraft(destination)).toBeNull();
});

// Giving the same dice a new meaning must not reuse an operation. Neither the
// mere presence of a request nor a previous in-character choice opts the player in.
it('does not answer a prompt with an ordinary matching roll or carry an NPC to OOC', async () => {
	const { screen, session, editor, submit, posted } = await compose();
	session.mockResolvedValueOnce(Response.json(status));
	await editor.fill(body);
	await screen.getByRole('button', { name: 'NPCs and roll requests' }).click();
	await screen.getByRole('button', { name: 'Use NPC: Pilot' }).click();
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await screen.getByRole('button', { name: 'Add roll' }).click();
	await submit.click();
	await expect.poll(() => posted.length).toBe(1);
	expect(posted[0]).toMatchObject({ register: 'out-of-character', roll: prompt.roll });
	expect(posted[0]).not.toHaveProperty('npc');
	expect(posted[0]).not.toHaveProperty('rollPrompt');
	await screen.getByRole('button', { name: 'Use roll: 1d20' }).click();
	await expect.element(submit).toBeDisabled();
	await screen.getByRole('button', { name: 'Prepare a different post' }).click();
	await submit.click();
	await expect.poll(() => posted.length).toBe(2);
	expect(posted[1]).toMatchObject({ roll: prompt.roll, rollPrompt: prompt.prompt });
	expect(posted[1].op).not.toBe(posted[0].op);
});

// A refusal must clear a stale assignment but cannot rule out a public copy.
// Falling back to narration on the next click could publish the same text twice.
it('preserves prose and blocks a silent second post after refusal', async () => {
	const { screen, session, editor, submit, posted } = await compose(async (_admitted, denied) =>
		denied()
	);

	session.mockResolvedValueOnce(Response.json(status));
	await editor.fill(body);
	await screen.getByRole('button', { name: 'NPCs and roll requests' }).click();
	await screen.getByRole('button', { name: 'Use NPC: Pilot' }).click();
	await screen.getByRole('button', { name: 'Use roll: 1d20' }).click();
	await submit.click();
	await expect
		.element(screen.getByRole('button', { name: 'Prepare a different post' }))
		.toBeVisible();
	await expect.element(editor).toHaveValue(body);
	await expect.element(submit).toBeDisabled();
	expect(screen.container.textContent).not.toContain(npc.name);
	await expect.element(screen.getByRole('button', { name: 'Add roll' })).toBeVisible();
	expect(posted).toHaveLength(1);
});

// Dropping unsupported fields on a forged retry would send different contents
// under the same key. Reject the operation at both sides of browser storage.
it('rejects a post with transient choices as a saved draft, even if injected into storage', async () => {
	const text = { op: nextTid(), body, register: 'in-character' };
	const signal = new AbortController().signal;
	const key = draftKey(destination);

	for (const choice of [
		{ mentions: [bob] },
		{ images: [{ jpeg: 'image', alt }] },
		{ npc },
		{ rollPrompt: prompt.prompt }
	]) {
		const draft = { ...text, ...choice };
		await expect(changeDraft(destination, null, draft, signal)).rejects.toThrow();
		expect(localStorage.getItem(key)).toBeNull();
		localStorage.setItem(key, JSON.stringify({ ...destination, ...draft }));
		expect(() => readDraft(destination)).toThrow(UnreadableDraft);
		localStorage.removeItem(key);
	}
});
