import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberPostControls from './MemberPostControls.svelte';
import { storedPostAttempt, storePostAttempt } from './post.js';

const selection = '2a5a0225-6296-45f1-8c43-2af5f3519bde';
const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const other = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const original = 'd7a35390-ad8f-4124-8e4f-2ac0a972e055';
const decision = { status: 'admitted', epoch: 1, seq: 4 };
const receipt = { ...decision, published: true };

function replies(
	...reports: Array<
		| Response
		| { status: 'prepared' | 'writeUnconfirmed' | 'admissionUnconfirmed' }
		| (typeof decision & { published?: boolean | string })
	>
) {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(await request.json());

		const report = reports.shift();

		return report instanceof Response ? report : Response.json(report);
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
	storePostAttempt(actor, null);
	storePostAttempt(other, null);
});

// Only the selected IC role goes to the private API. A stale selection must not follow an OOC post.
it('offers only assigned roles, binds the chosen role to the attempt and omits it on OOC posts', async () => {
	const requests = replies({ status: 'prepared' }, receipt, receipt);

	const memberRoles = [
		{ author: actor, id: '3lkpm73o53k42', name: 'Birch' },
		{ author: other, id: '3lkpm73o53k43', name: 'Maple' },
		{ author: actor, id: '3lkpm73o53k44', name: 'Ash' }
	];

	const screen = await render(MemberPostControls, { actor, selection, memberRoles });
	const roles = screen.getByRole('combobox', { name: 'Character', exact: true });
	const editor = screen.getByRole('textbox');
	const submit = screen.getByRole('button', { name: 'Post', exact: true });

	expect(roles.element()).not.toHaveTextContent('Maple');
	await editor.fill('Among the trees');
	await submit.click();
	expect(requests).toEqual([]);
	await roles.selectOptions(memberRoles[2].id);
	await submit.click();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await screen.getByRole('button', { name: 'Write another post' }).click();
	expect(requests[0]).toMatchObject({
		memberCharacter: memberRoles[2].id,
		register: 'in-character'
	});
	expect(requests[1]).toEqual(requests[0]);
	await roles.selectOptions(memberRoles[0].id);
	await screen.getByRole('combobox', { name: 'Posting as' }).selectOptions('out-of-character');
	await expect.element(roles).not.toBeInTheDocument();
	await editor.fill('A note');
	await submit.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests[2]).not.toHaveProperty('memberCharacter');
});

// A legacy affirmative decision must not look like publication, or expose a second send.
it('waits for a marked same-attempt report before offering a scene refresh', async () => {
	const requests = replies(decision, receipt);
	const onrefresh = vi.fn(async () => {});
	const screen = await render(MemberPostControls, { actor, selection, onrefresh });

	await screen.getByRole('textbox', { name: 'Write a post' }).fill('Not a persistent draft');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect
		.element(screen.getByRole('status'))
		.toHaveTextContent('Publication hasn’t been confirmed.');
	const attempt = storedPostAttempt(actor);

	expect(attempt).not.toBeNull();
	expect(screen.getByRole('button', { name: 'Refresh scene' }).elements()).toHaveLength(0);
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	expect(screen.getByRole('button', { name: 'Send the same draft again' }).elements()).toHaveLength(
		0
	);
	expect(requests).toEqual([
		{ action: 'send', attempt, selection, body: 'Not a persistent draft', register: 'in-character' }
	]);

	await screen.getByRole('button', { name: 'Check post status' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests.at(-1)).toEqual({ action: 'status', attempt });
	expect(requests).toHaveLength(2);
	expect(onrefresh).not.toHaveBeenCalled();
	await screen.getByRole('button', { name: 'Refresh scene' }).click();
	expect(onrefresh).toHaveBeenCalledOnce();
});

// A new page knows only an opaque UUID and cannot restore a draft or send on its own.
it('reloads without work, then checks and retries only the original attempt without a draft', async () => {
	storePostAttempt(actor, original);
	const requests = replies({ ...decision, published: 'true' }, receipt);
	const onrefresh = vi.fn(async () => {});
	const screen = await render(MemberPostControls, { actor, selection, onrefresh });
	const check = screen.getByRole('button', { name: 'Check post status' });

	await expect.element(check).toBeVisible();
	expect(requests).toEqual([]);
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	await check.click();
	await expect
		.element(screen.getByRole('status'))
		.toHaveTextContent('Publication hasn’t been confirmed.');
	await screen.getByRole('button', { name: 'Check publication' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toEqual([
		{ action: 'status', attempt: original },
		{ action: 'retry', attempt: original }
	]);
	expect(storedPostAttempt(actor)).toBe(original);
	expect(onrefresh).not.toHaveBeenCalled();
	expect(screen.getByRole('button', { name: 'Refresh scene' }).elements()).toHaveLength(0);
});

// An archive can block admission after the post was written. NotFound must
// not discard the attempt or prompt a replacement while its outcome is unknown.
it('checks the same private attempt after a denial without resending the draft', async () => {
	const requests = replies(Response.json({ error: 'NotFound' }, { status: 404 }), {
		status: 'admissionUnconfirmed'
	});

	const screen = await render(MemberPostControls, { actor, selection });
	await screen.getByRole('textbox').fill('Before archive');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Check post status');
	const attempt = storedPostAttempt(actor);
	expect(attempt).not.toBeNull();
	expect(requests).toHaveLength(1);
	expect(requests[0]).toMatchObject({ action: 'send', attempt, selection });
	expect(screen.getByRole('textbox').elements()).toHaveLength(0);
	await screen.rerender({ selection: null });
	await screen.getByRole('button', { name: 'Check post status' }).click();
	await expect
		.element(screen.getByRole('button', { name: 'Check and retry admission' }))
		.toBeVisible();
	expect(screen.getByRole('alert').elements()).toHaveLength(0);
	expect(requests.slice(1)).toEqual([{ action: 'status', attempt }]);
});

// A write may have reached the PDS just before the archive. Keep the receipt check,
// but don't offer to send that draft again or start a new one when it completes.
it('recovers an uncertain post without sending prose again in an archived World', async () => {
	const uncertain = { status: 'writeUnconfirmed' } as const;
	const requests = replies(uncertain, uncertain, receipt);
	const screen = await render(MemberPostControls, { actor, selection });
	await screen.getByRole('textbox').fill('Before archive');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	const resend = screen.getByRole('button', { name: 'Send the same draft again' });
	await expect.element(resend).toBeVisible();
	const attempt = storedPostAttempt(actor);
	await screen.rerender({ archived: true });
	await expect.element(resend).not.toBeInTheDocument();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Check post status' }).click();
	await screen.getByRole('button', { name: 'Check and retry admission' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Admitted and published.');
	await screen.getByRole('button', { name: 'Dismiss post result' }).click();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	expect(requests.slice(1)).toEqual([
		{ action: 'status', attempt },
		{ action: 'retry', attempt }
	]);
});

// An account switch can revoke the session before navigation. Cancelling it
// must preserve unsaved text, and a confirmed change must not prompt again.
it('protects unsaved private prose through cancelled and completed account changes', async () => {
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const message = 'A private draft to keep';
	await editor.fill(message);
	vi.stubGlobal('confirm', () => false);

	const change = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(change()).toBe(false);
	await expect.element(editor).toHaveValue(message);
	vi.stubGlobal('confirm', () => true);
	expect(change()).toBe(true);
	window.dispatchEvent(new Event('motet:leaving-account'));
	expect(window.dispatchEvent(new Event('beforeunload', { cancelable: true }))).toBe(true);
	expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(message);
});

// Switching in the same tab must not let another player check or discard my pending post.
it('preserves the first player’s pending post when the second dismisses their own', async () => {
	storePostAttempt(actor, original);
	const requests = replies(decision, receipt);
	const screen = await render(MemberPostControls, { actor: other, selection });
	await expect.element(screen.getByRole('textbox')).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Check post status' }))
		.not.toBeInTheDocument();
	await screen.getByRole('textbox').fill('A different player’s post');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await screen.getByRole('button', { name: 'Forget this request' }).click();
	await screen.getByRole('button', { name: 'Stop checking' }).click();
	await screen.unmount();
	const first = await render(MemberPostControls, { actor, selection });
	await first.getByRole('button', { name: 'Check post status' }).click();
	await expect.element(first.getByRole('status')).toHaveTextContent('Admitted and published.');
	expect(requests).toHaveLength(2);
	expect(requests[1]).toEqual({ action: 'status', attempt: original });
});

// A private retry must not re-open the dice picker or issue a second attempt.
it('requires prose, resends the frozen roll and starts the next post without dice', async () => {
	const requests = replies({ status: 'prepared' }, receipt);
	const screen = await render(MemberPostControls, { actor, selection });
	const editor = screen.getByRole('textbox', { name: 'Write a post' });
	const post = screen.getByRole('button', { name: 'Post', exact: true });
	const add = screen.getByRole('button', { name: 'Add roll' });
	await add.click();
	await editor.fill('   ');
	await post.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Write something');
	expect(requests).toEqual([]);
	await editor.fill('A narrow passage');
	await screen.getByRole('combobox', { name: 'Die size' }).selectOptions('other');
	await screen.getByRole('spinbutton', { name: 'Sides' }).fill('37');
	await post.click();
	await expect.element(screen.getByRole('button', { name: 'Remove roll' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Send the same draft again' }).click();
	await screen.getByRole('button', { name: 'Write another post' }).click();
	await expect.element(add).toBeVisible();
	expect(requests).toHaveLength(2);
	expect(requests[0]).toMatchObject({
		action: 'send',
		selection,
		roll: { count: 1, sides: 37, modifier: 0 }
	});
	expect(requests[1]).toEqual(requests[0]);
});
