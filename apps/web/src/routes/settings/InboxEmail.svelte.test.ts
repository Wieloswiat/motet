import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import InboxEmail from './InboxEmail.svelte';
import Notifications from './Notifications.svelte';

const did = 'did:plc:reader';
const other = 'did:plc:other';
const address = 'reader@example.test';
const code = '00001234';
const off = { actor: did, state: 'off' };
const pending = { actor: did, state: 'pending', revision: crypto.randomUUID(), hint: 'r…@e…' };
const daily = { ...pending, state: 'daily', revision: crypto.randomUUID() };

function replies(...responses: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(input, init));

		return responses.shift() ?? Response.error();
	});

	return requests;
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A saved frequency is neither consent nor a verified address. Merely opening Settings must not send mail.
it('offers no delivery control from a legacy preference when email is unavailable', async () => {
	const requests = replies(
		Response.json({
			actor: did,
			email: 'daily',
			push: true,
			player: 'all',
			watching: 'all',
			timeZone: 'UTC',
			subscriptions: []
		}),
		Response.json({ actor: did, state: 'unavailable' })
	);

	const screen = await render(Notifications, { did });
	await expect.element(screen.getByText('Unavailable')).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await expect.element(screen.getByText('Email preference')).not.toBeInTheDocument();
	await expect.element(screen.getByText('Opted in')).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	expect(await requests[1]?.json()).toEqual({ action: 'status' });
});

// Codes can start with zero. A wrong code must not enable reminders; disabling must target
// the verified revision, not the pending one. Neither address nor code belongs in a URL.
it('opts in only on verification and pins each change to the account and current revision', async () => {
	await page.viewport(320, 740);

	const requests = replies(
		Response.json(off),
		Response.json(pending),
		new Response(null, { status: 400 }),
		Response.json(daily),
		Response.json(off)
	);

	const screen = await render(InboxEmail, { did });

	const email = screen.getByLabelText('Email address');
	await email.fill(address);
	await screen.getByRole('button', { name: 'Send code' }).click();
	const digits = screen.getByLabelText('8-digit email code');
	const verify = screen.getByRole('button', { name: 'Verify and enable' });
	await digits.fill('12345678');
	await verify.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Invalid code/);
	await expect.element(digits).toHaveValue('');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await digits.fill(code);
	await verify.click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Opted in');
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await screen.getByRole('button', { name: 'Turn off and remove address' }).click();
	await expect.element(email).toHaveValue('');
	await expect.element(screen.getByText(pending.hint)).not.toBeInTheDocument();

	for (const request of requests) {
		expect(request.url).toBe(`${location.origin}/oauth/inbox-email`);
		expect(request.headers.get('X-Motet-Account')).toBe(did);
		expect(request.redirect).toBe('error');
		expect(request.credentials).toBe('same-origin');
	}

	expect(await Promise.all(requests.map((request) => request.json()))).toEqual([
		{ action: 'status' },
		{ action: 'request', address },
		{ action: 'verify', revision: pending.revision, code: '12345678' },
		{ action: 'verify', revision: pending.revision, code },
		{ action: 'remove', revision: daily.revision }
	]);
});

// The original request might commit after a browser timeout. Replaying a code request
// would send another message instead of discovering the pending enrollment.
it('rechecks a lost reply only on request, without resending mail', async () => {
	const requests = replies(Response.json(off), Response.error(), Response.json(pending));
	const screen = await render(InboxEmail, { did });
	await screen.getByLabelText('Email address').fill(address);
	await screen.getByRole('button', { name: 'Send code' }).click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/confirm the change/);
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	await screen.getByRole('button', { name: 'Check email status' }).click();
	await expect.element(screen.getByLabelText('8-digit email code')).toHaveValue('');
	expect(requests).toHaveLength(3);
	expect(await requests[2]?.json()).toEqual({ action: 'status' });
});

// A conflict or outage can invalidate a pending code. Never present stale actions or
// show the server's diagnostic body, even if it includes the address.
it.each([409, 429, 503])('requires a new status before acting after HTTP %i', async (status) => {
	const requests = replies(
		Response.json(pending),
		new Response(address, { status }),
		Response.json(off)
	);

	const screen = await render(InboxEmail, { did });
	await screen.getByRole('button', { name: 'Cancel verification' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText(address)).not.toBeInTheDocument();
	await expect.element(screen.getByText(pending.hint)).not.toBeInTheDocument();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Check email status' }).click();
	await expect.element(screen.getByLabelText('Email address')).toHaveValue('');
	expect(await requests[2]?.json()).toEqual({ action: 'status' });
});

// A switch can race a slow verification. It must not leave the former address or
// a button that could delete the previous account’s enrollment under the new cookie.
it('locks competing writes and discards a late verification after an account switch', async () => {
	const late = Promise.withResolvers<Response>();

	const requests = replies(
		Response.json(pending),
		late.promise,
		Response.json({ ...off, actor: other })
	);

	const screen = await render(InboxEmail, { did });

	const digits = screen.getByLabelText('8-digit email code');
	await digits.fill(code);
	await screen.getByRole('button', { name: 'Verify and enable' }).click();
	await expect.element(digits).toHaveValue('');
	await expect.element(digits).toBeDisabled();
	await expect.element(screen.getByRole('button', { name: 'Cancel verification' })).toBeDisabled();
	await screen.rerender({ did: other });
	await expect.element(screen.getByLabelText('Email address')).toBeVisible();
	expect(requests[1]?.signal.aborted).toBe(true);
	expect(requests[2]?.headers.get('X-Motet-Account')).toBe(other);
	late.resolve(Response.json(daily));
	await new Promise(requestAnimationFrame);
	await expect.element(screen.getByRole('status')).toHaveTextContent('Off');
	await expect.element(screen.getByText(pending.hint)).not.toBeInTheDocument();
});

// A suspended document can be restored without remounting. Drop the actual field value,
// not just the visible label, before returning control to the browser or account guard.
it.each([
	'visibilitychange',
	'pagehide',
	'motet:changing-account',
	'motet:leaving-account',
	'motet:stale-account'
])('forgets the code and address on %s', async (event) => {
	const requests = replies(Response.json(pending));
	const screen = await render(InboxEmail, { did });
	const digits = screen.getByLabelText('8-digit email code');
	await digits.fill(code);
	const input = digits.element();

	if (event === 'visibilitychange') {
		const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
		document.dispatchEvent(new Event(event));
		hidden.mockReturnValue(false);
		document.dispatchEvent(new Event(event));
	} else window.dispatchEvent(new Event(event));

	expect(input instanceof HTMLInputElement && input.value).toBe('');
	await expect.element(digits).not.toBeInTheDocument();
	await expect.element(screen.getByText(pending.hint)).not.toBeInTheDocument();
	expect(requests).toHaveLength(1);
});

// Receiving status from another account must not disclose even a masked hint.
it('rejects a mismatched status before disclosing enrollment or exposing removal', async () => {
	replies(Response.json({ ...daily, actor: other }));
	const screen = await render(InboxEmail, { did });
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/account changed/);
	await expect.element(screen.getByText(daily.hint)).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button')).not.toBeInTheDocument();
});

// An unreadable contact gives no evidence of consent. Even an unexpected hint must stay hidden.
it('offers only removal of the damaged revision, without claiming consent', async () => {
	const revision = crypto.randomUUID();

	const requests = replies(
		Response.json({ actor: did, state: 'reset', revision, hint: address }),
		Response.json(off)
	);

	const screen = await render(InboxEmail, { did });
	const remove = screen.getByRole('button', { name: 'Remove saved email setting' });
	await expect.element(remove).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await expect.element(screen.getByText(address)).not.toBeInTheDocument();
	await expect.element(screen.getByText('Opted in')).not.toBeInTheDocument();
	expect(screen.getByRole('button').elements()).toHaveLength(1);
	await remove.click();
	await expect.element(screen.getByLabelText('Email address')).toHaveValue('');
	expect(requests[1]?.headers.get('X-Motet-Account')).toBe(did);
	expect(await requests[1]?.json()).toEqual({ action: 'remove', revision });
});

// Disabling the service must not trap a pending enrollment or offer unusable verification.
it('allows only cancellation for a paused verification', async () => {
	const requests = replies(
		Response.json({ ...pending, paused: true }),
		Response.json({ actor: did, state: 'unavailable' })
	);

	const screen = await render(InboxEmail, { did });
	await expect.element(screen.getByText(/delivery is paused/)).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Cancel verification' }).click();
	await expect.element(screen.getByRole('status')).toHaveTextContent('Unavailable');
	expect(await requests[1]?.json()).toEqual({ action: 'remove', revision: pending.revision });
});
