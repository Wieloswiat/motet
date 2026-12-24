import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import RenewSession from './RenewSession.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const original = location.href;

afterEach(() => {
	vi.unstubAllGlobals();
	history.replaceState(history.state, '', original);
});

// Without a reason, a cancelled renewal looks like a button that did nothing.
// Sending the marker back would make AppView refuse the next attempt.
it('explains an unfinished renewal and retries without its query', async () => {
	history.replaceState(history.state, '', '?renewal=cancelled&attempt=private');
	const targets: unknown[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		targets.push((await request.formData()).get('returnTo'));

		return new Response(null, { status: 500 });
	});
	const screen = await render(RenewSession, { actor });
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/weren’t updated/);
	await screen.getByRole('button', { name: 'Update permissions' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Could not open/);
	expect(targets).toEqual([location.pathname]);
});

// The address is open to anyone who writes a link. Only known reasons may produce a message.
it('ignores an unknown renewal reason', async () => {
	history.replaceState(history.state, '', '?renewal=constructor');
	const screen = await render(RenewSession, { actor });
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
});

// A different tab can switch accounts while the provider response is still in flight.
it.each(['motet:stale-account', 'motet:leaving-account'])(
	'abandons a pending renewal on %s instead of following the old account’s approval link',
	async (event) => {
		const pending = Promise.withResolvers<Response>();
		let signal: AbortSignal | null | undefined;
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			signal = init.signal;

			return pending.promise;
		});
		const screen = await render(RenewSession, { actor });
		const button = screen.getByRole('button');
		await button.click();
		await expect.element(button).toBeDisabled();
		window.dispatchEvent(new Event(event));
		expect(signal?.aborted).toBe(true);
		pending.resolve(Response.json({ authorizeUrl: `${original}#old-approval` }));
		await expect.element(button).toBeEnabled();
		await expect.element(screen.getByRole('alert')).not.toBeInTheDocument();
		expect(location.href).toBe(original);
	}
);
