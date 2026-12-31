import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import { notifyAccounts } from '#lib/components/accounts.js';
import Membership from '#lib/components/Membership.svelte';
import Applications from './Applications.svelte';
import Recruiting from './Recruiting.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
const owner = 'did:plc:cccccccccccccccccccccccc';

const fields = [
	{ id: 'pace', kind: 'short', label: 'Posting pace', required: true },
	{ id: 'name', kind: 'short', label: 'Character name', required: true },
	{
		id: 'roles',
		kind: 'choice',
		label: 'Roles',
		options: ['Sailor', 'Bard'],
		required: true,
		multiple: true
	},
	{ id: 'pitch', kind: 'long', label: 'Background', required: false, limit: 2 }
];

const answers = [
	{ id: 'pace', value: ['Weekly'] },
	{ id: 'name', value: ['Tamsin'] },
	{ id: 'roles', value: ['Bard', 'Sailor'] },
	{ id: 'pitch', value: ['Secret heir'] }
];

const version = '3lmw35fjjxx2j';

const pending = {
	member: actor,
	version,
	revision: 'form',
	updatedAt: '2026-01-03T08:00:00Z',
	fields,
	answers,
	status: 'pending'
};

const details = {
	displayName: 'Reach',
	joinPolicy: 'approval',
	config: { rules: 'Write your own character.', recruiting: { fields } }
};

const status = {
	world,
	revision: 'form',
	joinPolicy: 'approval',
	closed: false,
	member: false,
	details,
	applications: []
};

const player = { actor, world, player: 'tamsin.example' };

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	sessionStorage.removeItem(`motet.publishCharacter.v1:${actor}:${world}:${version}`);
});

// A step button must not transmit private text or bypass a required answer.
it('keeps answers in the editor until review and respects the story limit', async () => {
	const requests = replies(Response.json(status));

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await expect.element(button('Character')).toBeDisabled();
	await screen.getByRole('checkbox').click();
	await screen.getByRole('textbox', { name: 'Posting pace' }).fill('Weekly');
	await button('Character').click();
	await screen.getByRole('textbox', { name: 'Character name' }).fill('  Tamsin  ');
	await screen.getByRole('checkbox', { name: 'Bard' }).click();
	await screen.getByRole('checkbox', { name: 'Sailor' }).click();
	await button('Story').click();
	const pitch = screen.getByRole('textbox', { name: /Background/ });
	await pitch.fill('Secret missing heir');
	await button('Review').click();
	await expect.element(pitch).toBeVisible();
	await pitch.fill('Secret heir');
	await button('Review').click();
	await expect.element(screen.getByText('Secret heir')).toBeVisible();
	await expect
		.element(screen.getByRole('checkbox', { name: /current reviewers/ }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('checkbox', { name: /private character draft/ }))
		.not.toBeChecked();
	expect(requests).toEqual([{ actor, world, action: 'status' }]);
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
});

// Leaving a shared browser account must remove private answers even if a refresh finishes later.
it.each(['motet:stale-account', 'motet:leaving-account'])(
	'clears the application and cancels outstanding reads on %s',
	async (event) => {
		replies(Response.json({ ...status, applications: [pending] }));
		const screen = await render(Applications, player);
		await screen.getByText('What you sent').click();
		await expect.element(screen.getByText('Secret heir')).toBeVisible();
		const refresh = Promise.withResolvers<Response>();
		let signal: AbortSignal | null | undefined;
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			signal = init.signal;

			return refresh.promise;
		});
		await screen.getByRole('button', { name: 'Refresh status' }).click();
		window.dispatchEvent(new Event(event));
		expect(signal?.aborted).toBe(true);
		refresh.resolve(
			Response.json({
				...status,
				applications: [{ ...pending, status: 'revise', note: 'Private feedback' }]
			})
		);
		await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
		await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
		await expect.element(screen.getByText('Private feedback')).not.toBeInTheDocument();
		await expect
			.element(screen.getByRole('button', { name: 'Withdraw application' }))
			.not.toBeInTheDocument();
	}
);

// A late answer from an interrupted read cannot reveal feedback, even after returning to the tab.
it('conceals the applicant’s submitted answers and cancels status checks on hide', async () => {
	replies(Response.json({ ...status, applications: [pending] }));
	const screen = await render(Applications, player);
	await screen.getByText('What you sent').click();
	await expect.element(screen.getByText('Secret heir')).toBeVisible();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent).not.toContain('Secret heir');
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));

	const late = Promise.withResolvers<Response>();
	const sent = vi.fn<(url: string, init: RequestInit) => Promise<Response>>(() => late.promise);
	vi.stubGlobal('fetch', sent);
	await screen.getByRole('button', { name: 'Check application access' }).click();
	window.dispatchEvent(new Event('motet:changing-account'));
	expect(sent.mock.calls[0][1].signal?.aborted).toBe(true);
	late.resolve(Response.json({ ...status, applications: [pending] }));
	await new Promise<number>(requestAnimationFrame);
	await expect.element(screen.getByText('What you sent')).not.toBeInTheDocument();
});

// A timeout must not create another application or overwrite a newer revision.
it('retries with the exact answers, prior version and operation key', async () => {
	const requests = replies(
		Response.json({ ...status, applications: [pending] }),
		Response.error(),
		Response.json({ ...status, applications: [pending] })
	);

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Edit application').click();
	await screen.getByRole('checkbox').click();
	await screen.getByRole('textbox', { name: 'Posting pace' }).fill(' Every day ');

	for (const name of ['Character', 'Story', 'Review']) await button(name).click();
	vi.stubGlobal('confirm', () => false);
	await button('Send application').click();
	await button('Retry change').click();
	await expect.element(button('Edit application')).toBeVisible();
	expect(requests[1]).toEqual({
		actor,
		world,
		op: expect.any(String),
		action: 'submit',
		version,
		answers: [{ id: 'pace', value: ['Every day'] }, ...answers.slice(1)],
		revision: 'form'
	});
	expect(requests[2]).toEqual(requests[1]);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(true);
});

// New form labels must not trick applicants into sending an answer to a different question with the same ID.
it('shows the original question but does not prefill a changed one on resubmission', async () => {
	const changed = fields.map((f) => (f.id === 'name' ? { ...f, label: 'Your real name' } : f));
	replies(
		Response.json({
			...status,
			revision: 'new',
			applications: [pending],
			details: { ...details, config: { recruiting: { fields: changed } } }
		})
	);
	const screen = await render(Applications, player);
	await screen.getByText('What you sent').click();
	await expect.element(screen.getByText('Character name')).toBeVisible();
	await screen.getByRole('button', { name: 'Edit application' }).click();
	await expect.element(screen.getByRole('textbox', { name: 'Posting pace' })).toHaveValue('Weekly');
	await screen.getByRole('checkbox').click();
	await screen.getByRole('button', { name: 'Character', exact: true }).click();
	await expect.element(screen.getByRole('textbox', { name: 'Your real name' })).toHaveValue('');
});

// Closing recruitment stops new applications, not a player's right to withdraw the exact one they reviewed.
it('requires confirmation and pins withdrawal to the old application even after closure', async () => {
	const requests = replies(
		Response.json({ ...status, closed: true, applications: [pending] }),
		Response.json({
			...status,
			closed: true,
			applications: [{ ...pending, status: 'withdrawn', fields: undefined, answers: undefined }]
		})
	);

	const screen = await render(Applications, player);
	await screen.getByRole('button', { name: 'Withdraw application' }).click();
	expect(requests).toHaveLength(1);
	await screen.getByRole('button', { name: 'Confirm withdrawal' }).click();
	await expect.element(screen.getByText('Application withdrawn')).toBeVisible();
	expect(requests.at(-1)).toEqual({
		actor,
		world,
		op: expect.any(String),
		action: 'withdraw',
		version
	});
	await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
});

// The public header can still show the archive after the owner has reopened recruitment.
it('offers editing again on a live refresh without resubmitting the application', async () => {
	const current = { ...status, applications: [pending] };

	const requests = replies(
		Response.json({
			...current,
			closed: true,
			details: { ...details, config: { ...details.config, archived: true } }
		}),
		Response.json(current)
	);

	const screen = await render(Applications, { ...player, archived: true });
	const edit = screen.getByRole('button', { name: 'Edit application' });
	await expect.element(screen.getByText('This World is archived.')).toBeVisible();
	await expect.element(edit).not.toBeInTheDocument();
	await screen.getByRole('button', { name: 'Refresh status' }).click();
	await edit.click();
	await expect.element(screen.getByRole('textbox', { name: 'Posting pace' })).toHaveValue('Weekly');
	const read = { actor, world, action: 'status' };
	expect(requests).toEqual([read, read]);
});

// A late archive must not erase the edit or treat it as the version that can be withdrawn.
it('keeps unsent changes separate from a requested revision when the World is archived', async () => {
	const requests = replies(
		Response.json({ ...status, applications: [{ ...pending, status: 'revise' }] }),
		Response.json({ ...status, closed: true })
	);

	const screen = await render(Applications, player);
	await screen.getByRole('button', { name: 'Edit application' }).click();
	await screen.getByRole('textbox', { name: 'Posting pace' }).fill('Every day');
	await screen.rerender({ archived: true });
	expect(requests).toEqual([{ actor, world, action: 'status' }]);
	await expect.element(screen.getByText('Every day')).toBeVisible();
	await screen.getByText('What you sent').click();
	await expect.element(screen.getByText('Weekly')).toBeVisible();
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Edit application' }))
		.not.toBeInTheDocument();
	vi.stubGlobal('confirm', () => false);
	await screen.getByRole('button', { name: 'Refresh status' }).click();
	await expect.element(screen.getByText('Every day')).toBeVisible();
	vi.stubGlobal('confirm', () => true);
	await screen.getByRole('button', { name: 'Withdraw application' }).click();
	await screen.getByRole('button', { name: 'Confirm withdrawal' }).click();
	await expect
		.poll(() => requests)
		.toEqual([
			{ actor, world, action: 'status' },
			{ actor, world, action: 'withdraw', version, op: expect.any(String) }
		]);
});

// A spare seat must not send an invited player through a form the World will reject.
it('offers the existing invitation instead of collecting answers', async () => {
	const requests = replies(Response.json({ ...status, invited: true, remaining: 2 }));
	const screen = await render(Applications, player);
	const link = screen.getByRole('link', { name: 'Check invitations' });
	await expect.element(link).toHaveAttribute('href', `/w/${encodeURIComponent(world)}/members`);
	await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
	expect(requests).toEqual([{ action: 'status', actor, world }]);
});

// A join must neither bypass consent nor send old answers. A global character link
// would lose the World the player just joined.
it('joins only against the reviewed open revision without sending old answers', async () => {
	const open = { ...status, joinPolicy: 'open', details: { ...details, joinPolicy: 'open' } };
	const requests = replies(Response.json(open), Response.json({ ...open, member: true }));
	const screen = await render(Applications, player);
	const join = screen.getByRole('button', { name: 'Join World' });
	await expect.element(join).toBeDisabled();
	await screen.getByRole('checkbox').click();
	await join.click();
	await expect.element(screen.getByRole('link', { name: 'Go to scenes' })).toBeVisible();
	await expect
		.element(screen.getByRole('link', { name: 'Your characters here' }))
		.toHaveAttribute('href', `/w/${encodeURIComponent(world)}/characters?show=mine`);
	expect(requests[1]).toEqual({
		actor,
		world,
		action: 'join',
		revision: 'form',
		op: expect.any(String)
	});
});

const accepted = {
	...status,
	member: true,
	applications: [{ ...pending, status: 'accepted', fields: undefined, answers: undefined }]
};

const withDraft = { ...accepted, draft: { name: 'Tamsin', summary: 'Secret heir' } };
const readStatus = { actor, world, action: 'status' };

// A refusal during retry does not prove that the first request failed.
it('keeps a lost submission through renewal without resending it on the account check', async () => {
	const current = { ...status, applications: [pending], reviewRevision: 'a'.repeat(43) };

	const requests = replies(
		Response.json(current),
		Response.error(),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		Response.json(current),
		Response.json(current)
	);

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Edit application').click();
	await screen.getByRole('checkbox').click();
	await screen.getByRole('textbox', { name: 'Posting pace' }).fill('Every day');

	for (const name of ['Character', 'Story', 'Review']) await button(name).click();
	await screen.getByRole('checkbox', { name: /private character draft/ }).click();
	await screen.getByRole('checkbox', { name: /current reviewers/ }).click();
	await button('Send application').click();
	await button('Retry change').click();
	const renew = screen.getByRole('link', { name: /Update permissions/ });
	await expect.element(renew).toHaveAttribute('target', '_blank');
	await expect.element(renew).toHaveAttribute('href', `/w/${encodeURIComponent(world)}/apply`);
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(screen.getByText('Every day')).not.toBeInTheDocument();
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain('Every day');
	await expect.element(button('Retry change')).not.toBeInTheDocument();
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await button('Check application access').click();
	await expect.element(screen.getByText('Every day')).toBeVisible();
	await expect.element(button('Send application')).toBeDisabled();
	expect(requests[1]).toMatchObject({
		action: 'submit',
		op: expect.any(String),
		answers: [{ id: 'pace', value: ['Every day'] }, ...answers.slice(1)],
		keepDraft: true,
		reviewRevision: current.reviewRevision
	});
	expect(requests).toEqual([readStatus, requests[1], requests[1], readStatus]);
	await button('Retry change').click();
	await expect.element(button('Edit application')).toBeVisible();
	expect(requests[4]).toEqual(requests[1]);
});

// A returning account must not reveal the draft before a fresh status, or edit a replacement version.
it('restores private character edits only for the same accepted application', async () => {
	const newer = {
		...withDraft,
		applications: [{ ...accepted.applications[0], version: '3lmw35fjjxx2z' }],
		draft: { name: 'River' }
	};

	const requests = replies(
		Response.json(withDraft),
		Response.json({ ...withDraft, applications: [{ ...accepted.applications[0], member: owner }] }),
		Response.json(withDraft),
		Response.json(newer)
	);

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const name = screen.getByRole('textbox', { name: 'Name', exact: true });
	await button('Review character draft').click();
	await name.fill('Unpublished edit');
	window.dispatchEvent(new Event('motet:stale-account'));
	expect(JSON.stringify([localStorage, sessionStorage, history.state])).not.toContain(
		'Unpublished edit'
	);
	await expect.element(name).not.toBeInTheDocument();
	await button('Check application access').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(name).not.toBeInTheDocument();
	await button('Check application access').click();
	await expect.element(name).toHaveValue('Unpublished edit');
	await expect.element(name).toBeEnabled();
	window.dispatchEvent(new Event('motet:stale-account'));
	await button('Check application access').click();
	await button('Review character draft').click();
	await expect.element(name).toHaveValue('River');
	expect(requests).toEqual([readStatus, readStatus, readStatus, readStatus]);
});

// A replacement question can reuse an ID while this tab waits for the account check.
it.each(['motet:stale-account', 'motet:changing-account', 'motet:account-check-failed'])(
	'recovers unsent answers under the original labels after %s without filling a replacement form',
	async (event) => {
		const next = fields.map((f) => (f.id === 'pace' ? { ...f, label: 'Work hours' } : f));

		const requests = replies(
			Response.json(status),
			Response.json(status),
			Response.json({
				...status,
				revision: 'new',
				details: { ...details, config: { recruiting: { fields: next } } }
			})
		);

		const screen = await render(Applications, player);
		const recheck = screen.getByRole('button', { name: 'Check application access' });
		const pace = screen.getByRole('textbox', { name: 'Posting pace' });
		await pace.fill('Private schedule');
		window.dispatchEvent(new Event(event));
		await expect.element(pace).not.toBeInTheDocument();
		await recheck.click();
		await expect.element(pace).toHaveValue('Private schedule');
		window.dispatchEvent(new Event('motet:stale-account'));
		await recheck.click();
		await expect.element(screen.getByText('Private schedule')).toBeVisible();
		await expect.element(screen.getByText('Posting pace')).toBeVisible();
		await expect.element(screen.getByText('Work hours')).not.toBeInTheDocument();
		await expect.element(screen.getByRole('textbox')).not.toBeInTheDocument();
		expect(requests).toEqual([readStatus, readStatus, readStatus]);
	}
);

// A switch can finish while an old status check is still in flight.
it('cannot restore a suspended editor after the player leaves the account', async () => {
	replies(Response.json(status));
	const screen = await render(Applications, player);
	const pace = screen.getByRole('textbox', { name: 'Posting pace' });
	await pace.fill('Private schedule');
	window.dispatchEvent(new Event('motet:stale-account'));
	const recheck = screen.getByRole('button', { name: 'Check application access' });
	const read = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', () => read.promise);
	await recheck.click();
	window.dispatchEvent(new Event('motet:leaving-account'));
	read.resolve(Response.json(status));
	await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
	await expect.element(recheck).not.toBeInTheDocument();
	await expect.element(pace).not.toBeInTheDocument();
});

// A live archive or a cancelled Back must not throw away the player's edits.
it('preserves a dirty character review until Back is confirmed and rechecks access', async () => {
	const requests = replies(Response.json(withDraft), Response.json(status));
	const screen = await render(Applications, player);
	await screen.getByRole('button', { name: 'Review character draft' }).click();
	const name = screen.getByRole('textbox', { name: 'Name', exact: true });
	await name.fill('New name');
	await screen.rerender({ archived: true });
	await expect.element(screen.getByRole('button', { name: 'Publish character' })).toBeDisabled();
	const back = screen.getByRole('button', { name: 'Back to application' });
	vi.stubGlobal('confirm', () => false);
	await back.click();
	await expect.element(name).toHaveValue('New name');
	expect(requests).toEqual([readStatus]);
	vi.stubGlobal('confirm', () => true);
	await back.click();
	await expect.element(screen.getByRole('textbox', { name: 'Posting pace' })).toBeVisible();
	await expect
		.element(screen.getByRole('button', { name: 'Discard draft' }))
		.not.toBeInTheDocument();
	expect(requests).toEqual([readStatus, readStatus]);
});

// After approval, an uncertain discard must not spill onto a replacement application.
it('warns before abandoning a lost discard and retries only the confirmed version', async () => {
	const requests = replies(Response.json(withDraft), Response.error(), Response.json(accepted));
	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Discard draft').click();
	await button('Cancel').click();
	await button('Discard draft').click();
	expect(requests).toEqual([readStatus]);
	await button('Confirm discard').click();
	await expect.element(button('Retry change')).toBeVisible();
	vi.stubGlobal('confirm', () => false);

	const switchAccount = () =>
		window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }));

	expect(switchAccount()).toBe(false);
	await button('Retry change').click();
	await expect.element(button('Refresh status')).toBeEnabled();
	await expect.element(button('Discard draft')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('link', { name: 'Go to scenes' })).toBeVisible();
	expect(switchAccount()).toBe(true);
	expect(requests[1]).toEqual({
		actor,
		world,
		action: 'discardDraft',
		version,
		op: expect.any(String)
	});
	expect(requests[2]).toEqual(requests[1]);
});

// A lost cleanup reply can mean the draft remains or that the discard landed late.
// Neither Back nor Refresh should publish a second character or discard a new draft.
it('rechecks the application after failed cleanup without repeating publication', async () => {
	const requests = replies(
		Response.json(withDraft),
		Response.json({ status: 'member', membersOnly: false }),
		Response.json(withDraft),
		Response.json(accepted),
		Response.error(),
		Response.json(withDraft),
		Response.json(withDraft),
		Response.json(accepted)
	);

	const respond = window.fetch;
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url.endsWith('.createCharacter')) {
			const { op }: { op: string } = JSON.parse(String(init.body));
			writes.push(op);

			return Response.json({
				...withDraft.draft,
				uri: `at://${actor}/at.motet.pilot.character/${op}`,
				rkey: op,
				cid: 'card'
			});
		}

		if (url.endsWith('.manageCharacter')) {
			const { rkey }: { rkey: string } = JSON.parse(String(init.body));
			writes.push(rkey);

			return Response.json({ world, author: actor, rkey, listingCid: 'listing' });
		}

		return respond(url, init);
	});
	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Review character draft').click();
	await button('Review character').click();
	await button('Publish character').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/draft/);
	await button('Back to application').click();
	await expect.element(button('Discard draft')).toBeVisible();
	await button('Review character draft').click();
	await expect.element(screen.getByRole('link', { name: 'Full card' })).toBeVisible();
	await expect.element(button('Publish character')).not.toBeInTheDocument();
	await expect.element(button('Retry World listing')).not.toBeInTheDocument();
	await button('Back to application').click();
	await button('Refresh status').click();
	await expect.element(button('Discard draft')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('link', { name: 'Go to scenes' })).toBeVisible();
	expect(writes).toEqual([expect.any(String), writes[0]]);
	expect(writes[0]).not.toBe(version);
	expect(requests).toEqual([
		readStatus,
		readStatus,
		readStatus,
		{ actor, world, action: 'reserveCharacter', version, op: writes[0] },
		{ actor, world, action: 'discardDraft', version, op: `published-${writes[0]}` },
		readStatus,
		readStatus,
		readStatus
	]);
});

// The owner cannot approve a stale form, or send feedback with an old selection after clicking another applicant.
it('binds reviewer actions to the exact applicant, version and current form', async () => {
	const other = {
		...pending,
		member: 'did:plc:dddddddddddddddddddddddd',
		version: '3lmw35fjjxx2k',
		answers: [{ id: 'name', value: ['River'] }]
	};

	const requests = replies(
		Response.json({
			...status,
			member: true,
			applications: [{ ...pending, revision: 'old' }, other]
		}),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(Applications, { actor: owner, world });
	await expect.element(screen.getByRole('button', { name: 'Ask for changes' })).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Approve' })).not.toBeInTheDocument();
	await screen.getByRole('button', { name: /River/ }).click();
	await screen.getByRole('button', { name: 'Approve' }).click();
	expect(requests).toHaveLength(1);
	const confirm = screen.getByRole('button', { name: 'Confirm approval' });
	await confirm.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(confirm).not.toBeInTheDocument();
	await expect.element(screen.getByText('River')).not.toBeInTheDocument();
	expect(requests[1]).toEqual({
		actor: owner,
		world,
		member: other.member,
		action: 'accept',
		revision: 'form',
		version: other.version,
		op: expect.any(String)
	});
});

// A type change must drop previous choices. A reordered label must stay paired with its own answer control.
it('previews the edited and reordered questions, never retired choices', async () => {
	const screen = await render(Recruiting, { details });
	await screen.getByRole('button', { name: /Roles/ }).click();
	await screen.getByRole('button', { name: 'Long text', exact: true }).click();
	await screen.getByRole('textbox', { name: 'Question' }).fill('Role details');
	await screen.getByRole('button', { name: 'Move up' }).click();
	await screen.getByRole('button', { name: 'Preview the form' }).click();
	await expect.element(screen.getByRole('textbox', { name: 'Role details' })).toBeVisible();
	await expect.element(screen.getByRole('checkbox', { name: 'Sailor' })).not.toBeInTheDocument();

	const order = screen
		.getByRole('textbox', { name: 'Role details' })
		.element()
		.compareDocumentPosition(screen.getByRole('textbox', { name: 'Character name' }).element());

	expect(order & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

// A mismatched response must not surface a different account's answers or offer actions on its behalf.
it('discards a response for another player without rendering its private application', async () => {
	replies(
		Response.json({
			...status,
			applications: [{ ...pending, member: owner, note: 'Another player’s note' }]
		})
	);
	const screen = await render(Applications, player);
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText('Another player’s note')).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Withdraw application' }))
		.not.toBeInTheDocument();
});

// A delayed retry after removal must not report a membership that no longer exists.
it('does not confirm an admission superseded before the reply', async () => {
	replies(
		Response.json({ ...status, member: true, applications: [pending] }),
		Response.error(),
		Response.json({ ...status, member: true })
	);
	const screen = await render(Applications, { actor: owner, world });

	for (const name of ['Approve', 'Confirm approval', 'Retry change'])
		await screen.getByRole('button', { name }).click();
	await expect.element(screen.getByText(/The application changed/)).toBeVisible();
	await expect.element(screen.getByText('Player admitted.')).not.toBeInTheDocument();
});

// A switched account must not leak its public characters into another player's private draft.
it('copies a public name only on explicit request from the same account', async () => {
	replies(Response.json(status));
	const screen = await render(Applications, player);
	await screen.getByRole('checkbox').click();
	await screen.getByRole('textbox', { name: 'Posting pace' }).fill('My private schedule');
	await screen.getByRole('button', { name: 'Character', exact: true }).click();
	const authors = [owner, actor];
	const reads: string[] = [];
	vi.stubGlobal('fetch', async (input: string) => {
		reads.push(input);
		const author = authors.shift();

		return Response.json({
			characters: [
				{ name: 'Tamsin', rkey: 'abc', uri: `at://${author}/at.motet.pilot.character/abc` }
			]
		});
	});
	const copy = screen.getByRole('button', { name: /from a public character/ });
	await copy.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	const card = screen.getByRole('button', { name: 'Tamsin' });
	await expect.element(card).not.toBeInTheDocument();
	await copy.click();
	await card.click();
	await expect
		.element(screen.getByRole('textbox', { name: 'Character name' }))
		.toHaveValue('Tamsin');
	expect(reads).toEqual([
		'/xrpc/at.motet.pilot.listCharacters',
		'/xrpc/at.motet.pilot.listCharacters'
	]);
});

// A lost submission may be retried only with the same audience and draft choice.
it('pins both opt-ins to the reviewed submission on retry and hides the stale roster', async () => {
	const reviewRevision = 'a'.repeat(43);

	const requests = replies(
		Response.json({ ...status, applications: [pending], reviewRevision }),
		Response.error(),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Edit application').click();
	await screen.getByRole('checkbox').click();

	for (const name of ['Character', 'Story', 'Review']) await button(name).click();
	const consent = screen.getByRole('checkbox', { name: /current reviewers/ });
	const draft = screen.getByRole('checkbox', { name: /private character draft/ });
	await expect.element(consent).not.toBeChecked();
	await expect.element(draft).toHaveAccessibleName(/Background → Summary/);
	await draft.click();
	await expect.element(consent).not.toBeChecked();
	await consent.click();
	await button('Send application').click();
	await button('Retry change').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/reviewers/);
	await expect.element(consent).not.toBeInTheDocument();
	expect(requests[1]).toEqual({
		actor,
		world,
		op: expect.any(String),
		action: 'submit',
		reviewRevision,
		keepDraft: true,
		answers,
		revision: 'form',
		version
	});
	expect(requests[2]).toEqual(requests[1]);
});

// Refresh must not silently transfer permission to the replacement reviewers.
it('resets to owner only on resubmission after a roster conflict', async () => {
	const required = fields.slice(0, 2);

	const original = {
		...status,
		details: { ...details, config: { recruiting: { fields: required } } },
		applications: [{ ...pending, fields: required, answers: answers.slice(0, 2) }],
		reviewRevision: 'a'.repeat(43)
	};

	const next = { ...original, reviewRevision: 'b'.repeat(43) };

	const requests = replies(
		Response.json(original),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(next),
		Response.json(next)
	);

	const screen = await render(Applications, player);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const consent = screen.getByRole('checkbox', { name: /current reviewers/ });

	async function edit() {
		await button('Edit application').click();
		await screen.getByRole('checkbox').click();
		await button('Character').click();
		await button('Review').click();
		await expect.element(consent).not.toBeChecked();
	}

	await edit();
	await consent.click();
	await button('Send application').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/reviewers/);
	expect(requests[1]).toMatchObject({ reviewRevision: original.reviewRevision });
	vi.stubGlobal('confirm', () => true);
	await button('Refresh applications').click();
	await edit();
	await button('Send application').click();
	await expect.element(button('Edit application')).toBeVisible();
	expect(requests[2]).toEqual(readStatus);
	expect(requests.at(-1)).toEqual({
		actor,
		world,
		action: 'submit',
		op: expect.any(String),
		version,
		answers: answers.slice(0, 2),
		revision: 'form'
	});
});

const reviewer = { actor: 'did:plc:dddddddddddddddddddddddd', world, player: 'river.example' };
const appointed = { ...status, member: true, reviewer: true };

const second = {
	...pending,
	member: 'did:plc:eeeeeeeeeeeeeeeeeeeeeeee',
	version: '3lmw35fjjxx2k',
	answers: [answers[0], { id: 'name', value: ['Céleste'] }, answers[2]]
};

// A filter must not search prose, send a private query or leave the previous player’s actions open.
it('narrows only the shared page by status, character name and player on a phone', async () => {
	await page.viewport(360, 780);

	const others = Array.from('fghijklm', (letter) => ({
		...pending,
		member: `did:plc:${letter.repeat(24)}`
	}));

	const cursor = others.at(-1)?.member;

	const requests = replies(
		Response.json(appointed),
		Response.json({
			...appointed,
			remaining: 1,
			applications: [pending, { ...second, status: 'revise', note: 'Change the port' }, ...others],
			cursor
		}),
		Response.json({
			...appointed,
			remaining: 0,
			closed: true,
			applications: [{ ...pending, member: 'did:plc:nnnnnnnnnnnnnnnnnnnnnnnn' }]
		})
	);

	const screen = await render(Applications, reviewer);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Review applications').click();
	const search = screen.getByRole('searchbox');
	await expect.element(screen.getByText('1 seat left')).toBeVisible();
	await expect.element(button('Approve')).toBeVisible();
	await button('Changes requested · 1').click();
	await expect.element(screen.getByText(/Change the port/)).toBeVisible();
	await expect.element(button('Approve')).not.toBeInTheDocument();
	await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
	await button('All · 10').click();
	await search.fill('ce\u0301les');
	await expect.element(screen.getByRole('heading', { name: 'Céleste' })).toBeVisible();
	await search.fill('Secret heir');
	await expect.element(button('Decline')).not.toBeInTheDocument();
	await expect.element(screen.getByText('No matches on this page.')).toBeVisible();
	await button('Clear filters').click();
	await search.fill(second.member);
	await expect.element(screen.getByText(/Change the port/)).toBeVisible();
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
	await button('Next applications').click();
	await expect.element(search).toHaveValue('');
	await expect.element(screen.getByText('No seats left')).toBeVisible();
	await expect.element(button('Approve')).not.toBeInTheDocument();
	expect(requests).toEqual([
		{ action: 'status', actor: reviewer.actor, world },
		{ action: 'list', actor: reviewer.actor, world },
		{ action: 'list', actor: reviewer.actor, world, cursor }
	]);
	const saved = JSON.stringify([localStorage, sessionStorage, history.state, location.href]);

	for (const term of ['ce\u0301les', 'Secret heir', second.member])
		expect(saved).not.toContain(term);
});

// Hiding removes the page. Recover feedback only after a fresh check for the same version, not by row number.
it('keeps unsent feedback with the reviewed application after an earlier withdrawal, never its replacement', async () => {
	await page.viewport(1152, 820);
	const list = { ...status, member: true, applications: [pending, second] };

	const requests = replies(
		Response.json(list),
		Response.json({ ...list, applications: [second] }),
		Response.json({ ...list, applications: [{ ...second, version: '3lmw35fjjxx2l' }] })
	);

	const screen = await render(Applications, { actor: owner, world });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const note = screen.getByRole('textbox', { name: 'What should change?' });
	await button('Next').click();
	await button('Ask for changes').click();
	await note.fill('Keep the lighthouse');
	vi.stubGlobal('confirm', () => false);
	await button('Previous').click();
	await expect.element(note).toHaveValue('Keep the lighthouse');
	await expect.element(screen.getByRole('searchbox')).toBeDisabled();
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(screen.container.textContent).not.toContain('Céleste');
	await expect.element(note).not.toBeInTheDocument();
	await expect.element(screen.getByRole('searchbox')).not.toBeInTheDocument();
	hidden.mockRestore();
	document.dispatchEvent(new Event('visibilitychange'));
	expect(requests).toHaveLength(1);
	await button('Refresh applications').click();
	await expect.element(note).toHaveValue('Keep the lighthouse');
	await expect.element(screen.getByRole('heading', { name: 'Céleste' })).toBeVisible();
	window.dispatchEvent(new Event('motet:changing-account'));
	await expect.element(note).not.toBeInTheDocument();
	await button('Refresh applications').click();
	await expect.element(button('Ask for changes')).toBeVisible();
	await expect.element(button('Send request')).not.toBeInTheDocument();
	await button('Ask for changes').click();
	await expect.element(note).toHaveValue('');
	expect(requests).toEqual(Array(3).fill({ action: 'list', actor: owner, world }));
});

// A decision can commit after the tab is hidden. Retrying must not target the first unfiltered row.
it('retries the exact filtered approval after an interruption without restoring answers', async () => {
	replies(Response.json({ ...status, member: true, applications: [pending, second] }));
	const screen = await render(Applications, { actor: owner, world });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await screen.getByRole('searchbox').fill('Céleste');
	await button('Approve').click();
	const sent = Promise.withResolvers<Request>();
	const late = Promise.withResolvers<Response>();
	vi.stubGlobal('fetch', (input: string, init: RequestInit) => {
		sent.resolve(new Request(new URL(input, location.origin), init));

		return late.promise;
	});
	await button('Confirm approval').click();
	const request = await sent.promise;
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));
	expect(request.signal.aborted).toBe(true);
	hidden.mockRestore();
	late.resolve(Response.json({ ...status, member: true, applications: [second] }));
	document.dispatchEvent(new Event('visibilitychange'));
	const attempts = replies(Response.json({ error: 'Forbidden' }, { status: 403 }));
	await button('Retry change').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/can’t access/);
	await expect.element(screen.getByRole('searchbox')).not.toBeInTheDocument();
	expect(screen.container.textContent).not.toContain('Céleste');
	expect(attempts).toEqual([await request.json()]);
	expect(attempts[0]).toMatchObject({
		actor: owner,
		world,
		action: 'accept',
		member: second.member,
		version: second.version,
		revision: 'form',
		op: expect.any(String)
	});
});

// The account may still be a player but no longer have permission to review.
it('never resumes another player’s answers from a suspended review queue', async () => {
	replies(Response.json(appointed), Response.json({ ...appointed, applications: [pending] }));
	const screen = await render(Applications, reviewer);
	await screen.getByRole('button', { name: 'Review applications' }).click();
	await expect.element(screen.getByText('Secret heir')).toBeVisible();
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(screen.getByRole('button', { name: 'Reload' })).toBeVisible();
	await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Check application access' }))
		.not.toBeInTheDocument();
});

// Visiting the application form must not fetch other players’ answers. A retry may outlive access to the decision.
it('opens the reviewer queue on request and drops answers on a terminal decision without claiming admission', async () => {
	const requests = replies(
		Response.json(appointed),
		Response.json({ ...appointed, applications: [pending] }),
		Response.error(),
		Response.json(appointed),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(Applications, reviewer);
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await expect.element(button('Review applications')).toBeVisible();
	expect(requests).toEqual([{ action: 'status', actor: reviewer.actor, world }]);
	await button('Review applications').click();
	await expect.element(screen.getByText('Secret heir')).toBeVisible();
	await button('Approve').click();
	await button('Confirm approval').click();
	await expect.element(button('Retry change')).toBeVisible();
	await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
	await button('Retry change').click();
	await expect.element(screen.getByText(/Decision recorded/)).toBeVisible();
	await expect.element(screen.getByText('Player admitted.')).not.toBeInTheDocument();
	expect(requests[2]).toEqual({
		action: 'accept',
		member: actor,
		actor: reviewer.actor,
		world,
		version,
		revision: 'form',
		op: expect.any(String)
	});
	expect(requests[3]).toEqual(requests[2]);
	await button('Refresh applications').click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(button('Update permissions')).not.toBeInTheDocument();
	expect(requests.at(-1)).toEqual({ action: 'list', actor: reviewer.actor, world });
});

// A stale status badge must never authorize the next list: the queue must still confirm reviewer access.
it('refuses another player’s application after losing the reviewer appointment', async () => {
	replies(
		Response.json(appointed),
		Response.json({ ...status, member: true, applications: [pending] })
	);
	const screen = await render(Applications, reviewer);
	await screen.getByRole('button', { name: 'Review applications' }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText('Secret heir')).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'Approve' })).not.toBeInTheDocument();
});

const member = { member: reviewer.actor, revision: 'membership-cid' };
const roster = { status: 'owner', membersOnly: false, invitations: [], members: [member] };
const labels = [{ did: reviewer.actor, handle: reviewer.player }];
const ownerView = { ...status, member: true, reviewers: [] };
const appointment = { ...member, version: '3lmw35fjjxx2z' };

// Neither a new membership of the same DID nor a later appointment may inherit an old confirmation.
it('appoints only a confirmed member and retries revocation against the exact appointment', async () => {
	const requests = replies(
		Response.json(roster),
		Response.json(labels),
		Response.json(ownerView),
		Response.json({ ...ownerView, reviewers: [appointment] }),
		Response.error(),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(Membership, { world, actor: owner });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await expect.element(screen.getByText('@river.example')).toBeVisible();
	expect(requests).toHaveLength(2);
	await button('Manage reviewers').click();
	await screen.getByRole('combobox', { name: 'Appoint a reviewer' }).selectOptions(member.member);
	const panel = screen.getByRole('region', { name: 'Application reviewers' });
	await expect.element(panel.getByText(member.member, { exact: true })).toBeVisible();
	expect(requests).toHaveLength(3);
	await button('Confirm appointment').click();
	await button('Revoke review access').click();
	expect(requests[3]).toEqual({
		action: 'appoint',
		actor: owner,
		world,
		...member,
		op: expect.any(String)
	});
	expect(requests).toHaveLength(4);
	await button('Confirm revocation').click();
	await button('Retry change').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Refresh membership/);
	await expect.element(button('Revoke review access')).not.toBeInTheDocument();
	expect(requests[4]).toEqual({
		action: 'revoke',
		actor: owner,
		world,
		...appointment,
		op: expect.any(String)
	});
	expect(requests[5]).toEqual(requests[4]);
});

// Switching accounts must remove the old roster before the next paint, not when a late request returns.
it.each(['motet:stale-account', 'motet:leaving-account'])(
	'clears reviewers and aborts their refresh on %s',
	async (event) => {
		replies(
			Response.json(roster),
			Response.json(labels),
			Response.json({ ...ownerView, reviewers: [appointment] })
		);
		const screen = await render(Membership, { actor: owner, world });
		await expect.element(screen.getByText('@river.example')).toBeVisible();
		await screen.getByRole('button', { name: 'Manage reviewers' }).click();
		const revoke = screen.getByRole('button', { name: 'Revoke review access' });
		await expect.element(revoke).toBeVisible();
		window.dispatchEvent(new Event('motet:changing-account'));
		window.dispatchEvent(new Event('motet:account-change-ended'));
		await expect.element(revoke).not.toBeInTheDocument();
		replies(
			Response.json(roster),
			Response.json(labels),
			Response.json({ ...ownerView, reviewers: [appointment] })
		);
		notifyAccounts([{ did: owner, handle: 'owner.test' }]);
		await expect.element(screen.getByText('@river.example')).toBeVisible();
		await screen.getByRole('button', { name: 'Manage reviewers' }).click();
		await expect.element(revoke).toBeEnabled();
		const refresh = Promise.withResolvers<Response>();
		let signal: AbortSignal | null | undefined;
		vi.stubGlobal('fetch', (_url: string, init: RequestInit) => {
			signal = init.signal;

			return refresh.promise;
		});
		const membership = screen.getByRole('region', { name: 'World membership' }).element();
		await screen.getByRole('button', { name: 'Refresh reviewers' }).click();
		window.dispatchEvent(new Event(event));
		expect(signal?.aborted).toBe(true);
		expect(membership.isConnected).toBe(false);
		refresh.resolve(Response.json({ ...ownerView, reviewers: [appointment] }));
		await expect.element(revoke).not.toBeInTheDocument();
	}
);
