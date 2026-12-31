import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { notifyAccounts } from '#lib/components/accounts.js';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import Manage from '../../routes/w/[world]/manage/+page.svelte';
import ConvertWorld from './ConvertWorld.svelte';
import WorldManager from './WorldManager.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const owner = { did: actor, handle: 'owner.test' };
const scope = { actor, world };
const current = { name: 'Harbour', revision: 'A'.repeat(43) };
const eligible = { ...scope, phase: 'public', revision: current.revision };
const status = { ...scope, action: 'status' };
const op = '3jzfcijpj2z2a';

const settings = {
	world,
	public: true,
	membersOnly: false,
	revision: current.revision,
	details: { displayName: current.name, joinPolicy: 'invite', config: { rules: 'Bring dice' } }
};

const data = {
	world: { did: world },
	session: owner,
	returnTo: `/w/${encodeURIComponent(world)}/manage`,
	reader: DEFAULT_PREFERENCES,
	worldReaders: [],
	canManageInvites: false,
	playerDomain: null,
	memberPlayEnabled: true
};

const button = (name: string) => page.getByRole('button', { name, exact: true });
const acknowledge = page.getByRole('checkbox', { name: /I understand/ });
const confirm = button('Make permanently members-only');
const proceed = page.getByRole('link', { name: 'Continue to private play' });

function recovery(...steps: (Response | Promise<Response>)[]) {
	const sent: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url !== '/xrpc/at.motet.pilot.convertWorld')
			return Response.json({ error: 'Forbidden' }, { status: 403 });
		sent.push(new Request(new URL(url, location.origin), init));

		return steps.shift() ?? Response.error();
	});

	return sent;
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A panel switch must not discard edits or authorize a different revision than the one the owner saw.
it('protects unsaved public rules and refuses to confirm against newer settings', async () => {
	await page.viewport(390, 844);

	const requests = replies(
		Response.json(settings),
		Response.json({ ...eligible, revision: 'B'.repeat(42) + 'A' })
	);

	await render(WorldManager, { ...scope, conversionEnabled: true });
	await button('About and rules').click();
	const rules = page.getByRole('textbox', { name: 'Table rules' });
	await rules.fill('Ask first');
	await button('Manage').click();
	await button('Make members-only').click();
	await expect.element(button('Check eligibility')).not.toBeInTheDocument();
	await button('Manage').click();
	await button('About and rules').click();
	await expect.element(rules).toHaveValue('Ask first');
	await rules.fill(settings.details.config.rules);
	await button('Manage').click();
	await button('Make members-only').click();
	await button('Check eligibility').click();
	await expect.element(button('Reload page')).toBeVisible();
	await expect.element(acknowledge).not.toBeInTheDocument();
	expect(requests).toEqual([{ ...scope, action: 'get' }, status]);
});

// Losing the first receipt cannot turn a check or a second click into a fresh conversion.
it('requires the public copy warning and fresh consent to retry exactly the same request', async () => {
	await page.viewport(390, 844);

	const requests = replies(
		Response.json(settings),
		Response.json(eligible),
		Response.error(),
		Response.json(eligible),
		Response.error()
	);

	await render(WorldManager, { ...scope, conversionEnabled: true });
	await button('Make members-only').click();
	await expect.element(acknowledge).not.toBeInTheDocument();
	await button('Check eligibility').click();
	const warning = page.getByText('Anyone can still download');
	await expect.element(warning).toBeVisible();
	await expect
		.element(warning)
		.toHaveTextContent(/ATProto\s+endpoints, including those Motet operates/);
	await expect.element(warning).toHaveTextContent(/Copies cannot be recalled/);
	await expect.element(warning).toHaveTextContent(/Public posts already\s+sent may still appear/);
	await expect.element(confirm).toBeDisabled();
	await acknowledge.click();
	expect(requests).toHaveLength(2);
	await confirm.click();
	await expect.element(button('Manage')).toBeDisabled();
	await expect.element(proceed).not.toBeInTheDocument();
	await button('Check status').click();
	const retry = button('Retry the same change');
	await expect.element(retry).toBeDisabled();
	await acknowledge.click();
	await retry.click();
	await expect.element(button('Check status')).toBeVisible();
	expect(requests[2]).toEqual({
		...scope,
		action: 'convert',
		op: expect.stringMatching(/^[2-7a-z]{13}$/),
		revision: current.revision,
		acknowledge: true
	});
	expect(requests).toEqual([{ ...scope, action: 'get' }, status, requests[2], status, requests[2]]);
});

// An old eligibility result cannot let the owner bypass a member’s changed choice.
it('keeps a blocked owner out of confirmation until a fresh check and explains roster sharing', async () => {
	const requests = replies(
		Response.json({ error: 'Conflict', message: 'Hidden player' }, { status: 409 }),
		Response.json(eligible)
	);

	const screen = await render(ConvertWorld, { ...scope, current });
	await button('Check eligibility').click();
	await expect.element(page.getByRole('alert')).toHaveTextContent(/roster sharing/);
	expect(screen.container.textContent).not.toContain('Hidden player');
	await expect.element(acknowledge).not.toBeInTheDocument();
	await expect.element(confirm).not.toBeInTheDocument();
	await button('Check eligibility').click();
	await expect.element(page.getByText('Current and future members')).toBeVisible();
	await expect.element(acknowledge).toHaveAccessibleName(/members will see my account ID/);
	await expect.element(confirm).toBeDisabled();
	expect(requests).toEqual([status, status]);
});

// Private play can be on before conversion launches. Neither entry point may offer it then.
it('keeps both conversion and recovery closed with only members-only play enabled', async () => {
	await page.viewport(390, 844);
	const props = { params: { world }, form: null, data };
	replies(Response.json(settings));
	const screen = await render(Manage, props);
	await expect.element(button('About and rules')).toBeVisible();
	await expect.element(button('Make members-only')).not.toBeInTheDocument();
	await screen.unmount();

	const sent = recovery();
	await render(Manage, props);
	await expect.element(button('Check duties')).toBeVisible();
	await expect.element(button('Check status')).not.toBeInTheDocument();
	expect(sent).toHaveLength(0);
});

// The manager and GM desk may both refuse reads after closing starts. Only status can supply the original operation.
it('recovers after owner settings close without starting again or navigating before completion', async () => {
	await page.viewport(1120, 800);

	const sent = recovery(
		Response.json({ ...scope, phase: 'closing', op }),
		Response.json({ ...scope, phase: 'checking', op }),
		Response.json({ ...scope, phase: 'membersOnly', op })
	);

	await render(Manage, {
		params: { world },
		form: null,
		data: { ...data, conversionEnabled: true }
	});
	await button('Check status').click();
	await expect.element(button('Continue change')).toBeVisible();
	expect(sent).toHaveLength(1);
	await button('Continue change').click();
	await expect.element(page.getByText(/Private play isn’t ready/)).toBeVisible();
	await expect.element(proceed).not.toBeInTheDocument();
	await button('Continue change').click();
	await expect.element(proceed).toHaveAttribute('href', '/play/continue');
	const resume = { ...scope, action: 'resume', op };
	expect(await Promise.all(sent.map((request) => request.json()))).toEqual([
		status,
		resume,
		resume
	]);

	for (const request of sent) expect(request.headers.get('X-Motet-Account')).toBe(actor);
});

// A response that outlives the tab or names a different operation is not proof of completion.
it('conceals an interrupted change until the same account checks the same operation', async () => {
	const late = Promise.withResolvers<Response>();

	const sent = recovery(
		Response.json({ ...scope, phase: 'closing', op }),
		late.promise,
		Response.json({ ...scope, op: '3jzfcijpj2z2b', phase: 'membersOnly' }),
		Response.json({ ...scope, phase: 'membersOnly', op })
	);

	const screen = await render(ConvertWorld, scope);
	await button('Check status').click();
	await button('Continue change').click();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent?.trim()).toBe('');
	expect(sent[1].signal.aborted).toBe(true);
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	late.resolve(Response.json({ ...scope, phase: 'membersOnly', op }));
	notifyAccounts([{ did: world, handle: 'other.test' }, owner]);
	await expect.element(button('Check status')).not.toBeInTheDocument();
	notifyAccounts([owner]);
	await expect.element(button('Check status')).toBeVisible();
	expect(sent).toHaveLength(2);
	await button('Check status').click();
	await expect.element(page.getByRole('alert')).toBeVisible();
	await expect.element(proceed).not.toBeInTheDocument();
	await button('Check status').click();
	await expect.element(proceed).toBeVisible();
	window.dispatchEvent(new Event('motet:changing-account'));
	expect(screen.container.querySelector('a')).toBeNull();
});

// Neither an unsupported host nor the recovery path may bypass the owner and public settings checks.
it('cannot start without verified eligibility, ownership and current public settings', async () => {
	const denied = Response.json({ error: 'Forbidden' }, { status: 403 });
	const requests = replies(new Response(null, { status: 404 }), denied, Response.json(eligible));

	for (const props of [{ ...scope, current }, { ...scope, current }, scope]) {
		const screen = await render(ConvertWorld, props);
		await button('current' in props ? 'Check eligibility' : 'Check status').click();
		await expect.element(page.getByRole('alert')).toBeVisible();
		await expect.element(acknowledge).not.toBeInTheDocument();
		await expect.element(confirm).not.toBeInTheDocument();
		await expect.element(button('Check eligibility')).not.toBeInTheDocument();
		await screen.unmount();
	}

	expect(requests).toEqual([status, status, status]);
});
