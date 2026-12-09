import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberPostControls from './MemberPostControls.svelte';
import { storedPostAttempt, storePostAttempt } from './post.js';

const selection = '2a5a0225-6296-45f1-8c43-2af5f3519bde';
const original = 'd7a35390-ad8f-4124-8e4f-2ac0a972e055';
const decision = { status: 'admitted', epoch: 1, seq: 4 };
const receipt = { ...decision, published: true };

function replies(...reports: Array<typeof decision & { published?: boolean | string }>) {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push(await request.json());

		return Response.json(reports.shift());
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
	storePostAttempt(null);
});

// A legacy affirmative decision must not look like publication, or expose a second send.
it('waits for a marked same-attempt report before offering a scene refresh', async () => {
	const requests = replies(decision, receipt);
	const onrefresh = vi.fn(async () => {});
	const screen = await render(MemberPostControls, { selection, onrefresh });

	await screen.getByRole('textbox', { name: 'Write a post' }).fill('Not a persistent draft');
	await screen.getByRole('button', { name: 'Post', exact: true }).click();
	await expect
		.element(screen.getByRole('status'))
		.toHaveTextContent('Publication hasn’t been confirmed.');
	const attempt = storedPostAttempt();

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
	storePostAttempt(original);
	const requests = replies({ ...decision, published: 'true' }, receipt);
	const onrefresh = vi.fn(async () => {});
	const screen = await render(MemberPostControls, { selection, onrefresh });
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
	expect(storedPostAttempt()).toBe(original);
	expect(onrefresh).not.toHaveBeenCalled();
	expect(screen.getByRole('button', { name: 'Refresh scene' }).elements()).toHaveLength(0);
});
