import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import SignInPage from '../../routes/sign-in/+page.svelte';
import SignIn from './SignIn.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
});

// A session lookup outage does not mean the browser has no saved login to replace.
it('offers a fresh session check instead of starting login or signup with unknown status', async () => {
	const screen = await render(SignInPage, {
		params: {},
		form: null,
		data: {
			session: null,
			sessionUnavailable: true,
			canManageInvites: false,
			playerDomain: null,
			memberPlayEnabled: false,
			signupHost: 'pds.test',
			returnTo: '/characters',
			notice: ''
		}
	});

	await expect
		.element(screen.getByRole('link', { name: 'Check again' }))
		.toHaveAttribute('href', '/sign-in?returnTo=%2Fcharacters');
	expect(
		screen.getByRole('button', { name: /Continue|Create an account/ }).elements()
	).toHaveLength(0);
});

// A short handle needs the hosted suffix, but appending it to an independent handle
// would send the reader to the wrong provider. Neither flow may replace a saved login.
it('qualifies only short names and binds both OAuth starts to the displayed account', async () => {
	const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	const returnTo = '/characters';
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		const request = new Request(new URL(input, location.origin), init);
		requests.push({
			path: input,
			actor: request.headers.get('X-Motet-Account'),
			...Object.fromEntries(await request.formData())
		});

		return new Response(null, { status: 409 });
	});

	const screen = await render(SignIn, {
		account: { did: actor, handle: 'alice.example' },
		returnTo,
		signupHost: 'pds.test',
		playerDomain: 'player.test'
	});

	const field = screen.getByRole('textbox', { name: 'Your handle' });
	const start = screen.getByRole('button', { name: 'Continue' });
	await expect
		.element(screen.getByRole('link', { name: 'Return as alice.example' }))
		.toHaveAttribute('href', '/');
	await field.fill('river');
	await expect.element(screen.getByText('@river.player.test')).toBeVisible();
	await start.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await field.fill(' @river.example ');
	await start.click();
	await screen.getByRole('button', { name: /Create an account/ }).click();
	const login = { path: '/oauth/sign-in', actor, add: 'true', returnTo };
	await expect
		.poll(() => requests)
		.toEqual([
			{ ...login, identifier: 'river.player.test' },
			{ ...login, identifier: 'river.example' },
			{ ...login, path: '/oauth/sign-up' }
		]);
});

// A slow provider must not pull a reader back into login after “Return as…”.
it('cancels the pending login when the account screen is left', async () => {
	const pending = Promise.withResolvers<Response>();
	let signal: AbortSignal | null | undefined;
	vi.stubGlobal('fetch', (_url: RequestInfo | URL, init?: RequestInit) => {
		signal = init?.signal;

		return pending.promise;
	});

	const screen = await render(SignIn, {
		account: { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'alice.example' },
		returnTo: '/',
		signupHost: 'pds.test'
	});

	await screen.getByRole('textbox').fill('river.example');
	await screen.getByRole('button', { name: 'Continue' }).click();
	expect(signal?.aborted).toBe(false);
	await screen.unmount();
	expect(signal?.aborted).toBe(true);
	pending.resolve(Response.error());
});

// A stale browser must not silently discard saved accounts by retrying through sign-up.
it('requires consent to replace expired sessions on either OAuth start', async () => {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (_: string, init: RequestInit) => {
		if (!(init.body instanceof URLSearchParams)) throw new Error('Expected a sign-in form');

		requests.push(Object.fromEntries(init.body));

		return Response.json({ reason: 'replace' }, { status: 409 });
	});
	const screen = await render(SignIn, { account: null, returnTo: '/', signupHost: 'pds.test' });
	const login = screen.getByRole('button', { name: 'Continue' });
	const signup = screen.getByRole('button', { name: /Create an account/ });
	await screen.getByRole('textbox').fill('river.example');
	await login.click();
	await expect
		.element(screen.getByRole('alert'))
		.toHaveTextContent(/removes the other saved accounts/);
	await expect.element(login).toBeDisabled();
	await expect.element(signup).toBeDisabled();
	await screen.getByRole('checkbox').click();
	await signup.click();
	await expect.element(screen.getByRole('checkbox')).not.toBeChecked();
	expect(requests).toEqual([
		{ returnTo: '/', identifier: 'river.example' },
		{ returnTo: '/', replace: 'true' }
	]);
});

// A remote sign-out must not force a browser to discard its other accounts,
// or let signup silently opt in to restoring them.
it('offers fresh sign-in to keep saved accounts and separates consent to remove them', async () => {
	const requests: object[] = [];
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		if (!(init.body instanceof URLSearchParams)) throw new Error('Expected a sign-in form');
		requests.push({ path, ...Object.fromEntries(init.body) });

		return Response.json({ reason: 'resume' }, { status: 409 });
	});
	const screen = await render(SignIn, { account: null, returnTo: '/', signupHost: 'pds.test' });
	const signup = screen.getByRole('button', { name: /Create an account/ });
	await screen.getByRole('textbox').fill('river.example');
	await screen.getByRole('button', { name: 'Continue' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/same account/);
	await expect.element(signup).toBeDisabled();
	await screen.getByRole('button', { name: 'Sign in and keep accounts' }).click();
	await screen.getByRole('checkbox').click();
	await signup.click();
	await expect.element(signup).toBeDisabled();
	await expect.element(screen.getByRole('checkbox')).not.toBeChecked();
	const signIn = { path: '/oauth/sign-in', returnTo: '/', identifier: 'river.example' };
	expect(requests).toEqual([
		signIn,
		{ ...signIn, resume: 'true' },
		{ path: '/oauth/sign-up', returnTo: '/', replace: 'true' }
	]);
});
