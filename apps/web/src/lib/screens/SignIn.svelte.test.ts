import { afterEach, expect, it, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import SignInPage from '../../routes/sign-in/+page.svelte';
import SignIn from './SignIn.svelte';

afterEach(() => {
	vi.useRealTimers();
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

function authStarts(reply: (path: string, init: RequestInit) => Response | Promise<Response>) {
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) =>
		path === '/oauth/sign-in-hints' ? Response.json([]) : reply(path, init)
	);
}

// A short handle needs the hosted suffix, but appending it to an independent handle
// would send the reader to the wrong provider. Neither flow may replace a saved login.
it('qualifies only short names and binds both OAuth starts to the displayed account', async () => {
	const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	const returnTo = '/characters';
	const requests: object[] = [];
	authStarts(async (input, init) => {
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

	const field = screen.getByRole('combobox', { name: 'Your handle' });
	const start = screen.getByRole('button', { name: 'Continue' });
	await expect
		.element(screen.getByRole('link', { name: 'Return as alice.example' }))
		.toHaveAttribute('href', '/');
	await field.fill('river');
	await expect.element(screen.getByRole('status').getByText('@river.player.test')).toBeVisible();
	await start.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	// Code-shaped names are excluded from search, not from explicit sign-in.
	await field.fill('green-river');
	await start.click();
	await field.fill(' @river.example ');
	await start.click();
	await screen.getByRole('button', { name: /Create an account/ }).click();
	const login = { path: '/oauth/sign-in', actor, add: 'true', returnTo };
	await expect
		.poll(() => requests)
		.toEqual([
			{ ...login, identifier: 'river.player.test' },
			{ ...login, identifier: 'green-river.player.test' },
			{ ...login, identifier: 'river.example' },
			{ ...login, path: '/oauth/sign-up' }
		]);
});

// A slow provider must not pull a reader back into login after “Return as…”.
it('cancels the pending login when the account screen is left', async () => {
	const pending = Promise.withResolvers<Response>();
	let signal: AbortSignal | null | undefined;
	authStarts((_path, init) => {
		signal = init.signal;

		return pending.promise;
	});

	const screen = await render(SignIn, {
		account: { did: 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa', handle: 'alice.example' },
		returnTo: '/',
		signupHost: 'pds.test'
	});

	await screen.getByRole('combobox').fill('river.example');
	await screen.getByRole('button', { name: 'Continue' }).click();
	expect(signal?.aborted).toBe(false);
	await screen.unmount();
	expect(signal?.aborted).toBe(true);
	pending.resolve(Response.error());
});

// A stale browser must not silently discard saved accounts by retrying through sign-up.
it('requires consent to replace expired sessions on either OAuth start', async () => {
	const requests: object[] = [];
	authStarts((_path, init) => {
		if (!(init.body instanceof URLSearchParams)) throw new Error('Expected a sign-in form');

		requests.push(Object.fromEntries(init.body));

		return Response.json({ reason: 'replace' }, { status: 409 });
	});
	const screen = await render(SignIn, { account: null, returnTo: '/', signupHost: 'pds.test' });
	const login = screen.getByRole('button', { name: 'Continue' });
	const signup = screen.getByRole('button', { name: /Create an account/ });
	await screen.getByRole('combobox').fill('river.example');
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
	authStarts((path, init) => {
		if (!(init.body instanceof URLSearchParams)) throw new Error('Expected a sign-in form');
		requests.push({ path, ...Object.fromEntries(init.body) });

		return Response.json({ reason: 'resume' }, { status: 409 });
	});
	const screen = await render(SignIn, { account: null, returnTo: '/', signupHost: 'pds.test' });
	const signup = screen.getByRole('button', { name: /Create an account/ });
	await screen.getByRole('combobox').fill('river.example');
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

const loginProps = {
	account: null,
	signupHost: null,
	returnTo: '/characters',
	playerDomain: 'player.test'
};

const river = {
	did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb',
	handle: 'river.example',
	displayName: 'River Song'
};

// A pasted password, destination, signed-in actor or unfinished edit must not reach a directory.
it('sends only settled handle prefixes, anonymously, and keeps two letters on Motet', async () => {
	vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		requests.push(new Request(new URL(path, location.origin), init));

		return Response.json([]);
	});
	const screen = await render(SignIn, { ...loginProps, account: river });
	const field = screen.getByRole('combobox');

	for (const value of [
		'r',
		' @river ',
		'me@example.org',
		river.did,
		'https://pds.example',
		'pds-abcdefgh27',
		'12345678',
		'ABCDE-FGHJK',
		'abcdefgh'.repeat(3),
		'abcd-efgh-ijkl-mnop',
		'eyJabc.def.ghij',
		'a'.repeat(254)
	]) {
		await field.fill(value);
		await vi.advanceTimersByTimeAsync(500);
	}

	field.element().dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
	await field.fill('midway');
	await vi.advanceTimersByTimeAsync(500);
	field.element().dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }));
	await field.fill('rapid');
	await field.fill('ri');
	await vi.advanceTimersByTimeAsync(500);
	await field.fill('@River.PDS.Motet.TEST');
	await vi.advanceTimersByTimeAsync(500);
	await field.fill('green-river.example');
	await vi.advanceTimersByTimeAsync(500);
	await field.fill('@Riv');
	await vi.advanceTimersByTimeAsync(500);

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/oauth/sign-in-hints`);
		expect(request.credentials).toBe('omit');
		expect(request.referrerPolicy).toBe('origin');
		expect(request.cache).toBe('no-store');
		expect(request.headers.has('X-Motet-Account')).toBe(false);
	}

	const bodies = await Promise.all(requests.map((request) => request.json()));
	expect(bodies).toHaveLength(6);
	expect(bodies).toEqual(
		expect.arrayContaining([
			{ source: 'motet', query: 'ri' },
			{ source: 'motet', query: 'river.pds.motet.test' },
			{ source: 'motet', query: 'green-river.example' },
			{ source: 'bluesky', query: 'green-river.example' },
			{ source: 'motet', query: 'riv' },
			{ source: 'bluesky', query: 'riv' }
		])
	);
});

// Waiting for the slower directory, or replacing the highlighted row with a new result,
// could lead to the wrong sign-in. Names and DIDs are never login targets.
it('merges both directories once per DID and handle without stealing the keyboard selection', async () => {
	const bluesky = Promise.withResolvers<Response>();
	const starts: object[] = [];
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		const request = new Request(new URL(path, location.origin), init);

		if (path === '/oauth/sign-in-hints') {
			const { source } = await request.json();

			return source === 'bluesky' ? bluesky.promise : Response.json([river]);
		}

		starts.push({ path, ...Object.fromEntries(await request.formData()) });

		return Response.error();
	});
	const screen = await render(SignIn, loginProps);
	const field = screen.getByRole('combobox');
	await field.fill('riv');
	const option = screen.getByRole('option', { name: /River Song/ });
	await expect.element(option).toHaveTextContent('@river.example');
	await userEvent.keyboard('{ArrowUp}');
	await expect.element(option).toHaveAttribute('aria-selected', 'true');
	bluesky.resolve(
		Response.json([
			{ ...river, handle: 'river.old.example' },
			{ ...river, did: 'did:plc:cccccccccccccccccccccccc' },
			{
				did: 'did:plc:dddddddddddddddddddddddd',
				handle: 'riverbank.example',
				displayName: 'Riverbank'
			}
		])
	);
	await expect.element(screen.getByRole('option', { name: /Riverbank/ })).toBeVisible();
	expect(screen.getByRole('option').elements()).toHaveLength(4);
	await userEvent.keyboard('{Enter}');
	await expect.element(field).toHaveValue('river.example');
	await expect.element(field).toHaveAttribute('aria-expanded', 'false');
	expect(starts).toEqual([]);
	await userEvent.keyboard('{Enter}');
	await expect
		.poll(() => starts)
		.toEqual([
			{ path: '/oauth/sign-in', returnTo: loginProps.returnTo, identifier: 'river.example' }
		]);
});

// A late response after Escape must not restore a choice or trap Enter in the dropdown.
it('abandons both delayed searches on edit and Escape, then submits the typed custom handle', async () => {
	const first = Promise.withResolvers<void>();
	const second = Promise.withResolvers<void>();
	const signals: AbortSignal[] = [];
	const starts: object[] = [];
	vi.stubGlobal('fetch', async (path: string, init: RequestInit) => {
		if (init.body instanceof URLSearchParams) {
			starts.push({ path, ...Object.fromEntries(init.body) });

			return Response.error();
		}

		if (init.signal) signals.push(init.signal);
		await (signals.length <= 2 ? first.promise : second.promise);

		return Response.json([river]);
	});
	const screen = await render(SignIn, loginProps);
	const field = screen.getByRole('combobox');
	await field.fill('riv');
	await expect.poll(() => signals.length).toBe(2);
	await userEvent.keyboard('{ArrowDown}');
	await field.fill('riverbank.example');
	expect(signals.every((signal) => signal.aborted)).toBe(true);
	await expect.poll(() => signals.length).toBe(4);
	first.resolve();
	await new Promise<number>(requestAnimationFrame);
	expect(screen.getByRole('option').elements()).toHaveLength(0);
	await userEvent.keyboard('{Escape}');
	expect(signals.every((signal) => signal.aborted)).toBe(true);
	second.resolve();
	await new Promise<number>(requestAnimationFrame);
	await expect.element(field).toHaveAttribute('aria-expanded', 'false');
	await userEvent.keyboard('{Enter}');
	expect(starts).toEqual([
		{ path: '/oauth/sign-in', returnTo: loginProps.returnTo, identifier: 'riverbank.example' }
	]);
});

// Failed directory lookups must not prevent a player from choosing a known suffix by touch.
it('keeps suffixes distinct from matches during an outage and does not sign in on click', async () => {
	const starts: object[] = [];
	vi.stubGlobal('fetch', async (_path: string, init: RequestInit) => {
		if (init.body instanceof URLSearchParams) starts.push(Object.fromEntries(init.body));

		return Response.error();
	});
	const screen = await render(SignIn, loginProps);
	const field = screen.getByRole('combobox');
	await field.fill('river');
	await expect.element(screen.getByRole('status')).toHaveTextContent(/unavailable/);
	await screen.getByRole('option', { name: /bsky\.social.*Complete/ }).click();
	await expect.element(field).toHaveValue('river.bsky.social');
	expect(starts).toEqual([]);
	await screen.getByRole('button', { name: 'Continue' }).click();
	expect(starts).toEqual([{ returnTo: loginProps.returnTo, identifier: 'river.bsky.social' }]);
});
