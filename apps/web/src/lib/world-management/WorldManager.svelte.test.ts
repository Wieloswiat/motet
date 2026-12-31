import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import WorldManager from './WorldManager.svelte';
import WorldAbout from './WorldAbout.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';

const details = {
	displayName: 'Harbour',
	joinPolicy: 'invite',
	config: { theme: { preset: 'ledger' }, rules: 'No spoilers.' }
};

const settings = { world, revision: 'first', public: true, membersOnly: false, details };

// Converted Worlds require the private audience on every operation, including owner rechecks.
const privateOwner = { world, actor, membersOnly: true };
const privateGet = { ...privateOwner, action: 'get' };

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// Rebuilding a paused call from the form could otherwise discard its saved questions or change its identity.
it('saves a theme change without rewriting recruiting, place or rules settings', async () => {
	await page.viewport(390, 844);

	const config = {
		...details.config,
		recruiting: {
			title: 'The harbour',
			fields: [{ id: 'memory', label: 'What did you bring?', kind: 'short' }]
		},
		locations: [{ id: '3jzfcijpj2z2a', name: 'Quay', archived: false }]
	};

	const requests = replies(
		Response.json({ ...settings, details: { ...details, config } }),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	await screen.getByRole('button', { name: 'Theme', exact: true }).click();
	await screen.getByRole('radio', { name: 'Fantasy' }).click();
	await screen.getByRole('button', { name: 'Save changes' }).click();
	await expect.element(screen.getByRole('button', { name: /Retry/ })).toBeVisible();
	expect(requests[1]).toMatchObject({
		revision: settings.revision,
		details: { ...details, config: { ...config, theme: { preset: 'vellum' } } }
	});
});

// Closing applications must remove the public call even if the owner kept a draft form.
it('stops advertising recruitment without hiding public rules after closing', async () => {
	const overview = {
		did: world,
		joinPolicy: 'open',
		config: { ...details.config, recruiting: { title: 'Looking for sailors', seats: 0 } }
	};

	const screen = await render(WorldAbout, { world: overview });
	await expect.element(screen.getByText('Looking for sailors')).toBeVisible();
	await expect.element(screen.getByText('Player limit: 0')).toBeVisible();
	await screen.rerender({ world: { ...overview, joinPolicy: 'invite' } });
	await expect.element(screen.getByText('Looking for sailors')).not.toBeInTheDocument();
	await expect.element(screen.getByText('No spoilers.')).toBeVisible();
});

// A phone drill-in must not drop edits or fetch a roster on the way back.
it('preserves one draft across panels without sending it', async () => {
	await page.viewport(390, 844);
	const requests = replies(Response.json(settings));
	const screen = await render(WorldManager, { world, actor });
	const about = screen.getByRole('button', { name: 'About and rules' });
	await about.click();
	await screen.getByRole('textbox', { name: 'Tags' }).fill('Ships, Fog, ships');
	await screen.getByRole('button', { name: 'Manage', exact: true }).click();
	await screen.getByRole('button', { name: 'Recruiting' }).click();
	await expect.element(screen.getByRole('button', { name: 'Save changes' })).toBeEnabled();
	await screen.getByRole('button', { name: 'Manage', exact: true }).click();
	await about.click();
	await expect.element(screen.getByRole('button', { name: 'Remove Fog' })).toBeVisible();
	await expect.element(screen.getByRole('button', { name: /Remove Ships/i })).toBeVisible();
	expect(requests).toEqual([{ world, actor, action: 'get' }]);
});

// Leaving a panel or losing the response must not drop its edits or mint another ID on retry.
it('saves locations, arcs and the announcement together under one owner revision', async () => {
	await page.viewport(390, 844);
	const quay = { id: '3jzfcijpj2z2a', name: 'Quay' };
	const config = { ...details.config, locations: [quay] };

	const requests = replies(
		Response.json({ ...settings, details: { ...details, config } }),
		Response.error(),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Locations').click();
	await button('Archive Quay').click();
	await expect.element(button('Restore Quay')).toBeVisible();
	await button('Add location').click();
	await screen.getByRole('textbox', { name: 'Location name' }).fill('  Beacon ');
	await screen.getByRole('textbox', { name: 'Description' }).fill('On the headland. ');
	await button('Manage').click();
	await button('Story arcs').click();
	await button('Add arc').click();
	await screen.getByRole('textbox', { name: 'Arc name' }).fill(' Blockade');
	await button('Manage').click();
	await button('Announcement').click();
	await screen.getByRole('textbox', { name: 'Announcement title' }).fill(' Dusk ');
	await button('Save changes').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/announcement/i);
	expect(requests).toHaveLength(1);
	await screen.getByRole('textbox', { name: 'Message' }).fill(' Light the beacon. ');
	await button('Save changes').click();
	await button('Retry save').click();
	await expect.poll(() => requests.length).toBe(3);
	const id = expect.stringMatching(/^[2-7a-z]{13}$/);
	expect(requests[1]).toEqual({
		world,
		actor,
		action: 'save',
		op: expect.any(String),
		revision: 'first',
		details: {
			...details,
			config: {
				...config,
				locations: [
					{ ...quay, archived: true },
					{ id, name: 'Beacon', description: 'On the headland.' }
				],
				arcs: [{ id, name: 'Blockade' }],
				announcement: { title: 'Dusk', body: 'Light the beacon.' }
			}
		}
	});
	expect(requests[2]).toEqual(requests[1]);
});

// A cleared notice must not erase the arc or silently turn a rename into a new reference.
it('can restore and rename an archived arc while taking down the announcement', async () => {
	await page.viewport(390, 844);
	const id = '3jzfcijpj2z2a';

	const config = {
		...details.config,
		arcs: [{ id, name: 'Storm', archived: true }],
		announcement: { title: 'Storm warning', body: 'Stay inside.' }
	};

	const requests = replies(
		Response.json({ ...settings, details: { ...details, config } }),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Announcement').click();
	await button('Clear announcement').click();
	await button('Manage').click();
	await button('Story arcs').click();
	await button('Restore Storm').click();
	await button('Storm').click();
	const name = screen.getByRole('textbox', { name: 'Arc name' });
	await name.fill('é'.repeat(81));
	await button('Save changes').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Story arcs/);
	expect(requests).toHaveLength(1);
	await name.fill('After the storm');
	await button('Save changes').click();
	await expect.element(button('Retry save')).toBeVisible();
	expect(requests[1]).toMatchObject({ action: 'save', revision: 'first' });
	expect(requests[1]).toHaveProperty('details.config', {
		...details.config,
		arcs: [{ id, name: 'After the storm' }]
	});
});

// The first page may include past decisions. Count only outstanding reviews and never leak answers.
it('separates pending applications from decisions and invitations on the owner dashboard', async () => {
	await page.viewport(1120, 800);
	replies(
		Response.json(settings),
		Response.json({
			world,
			cursor: 'more',
			applications: [
				{ status: 'declined' },
				{ status: 'pending', answers: [{ id: 'name', value: ['Secret note'] }] }
			]
		}),
		Response.json({ status: 'owner', invitations: [{ member: actor }, { member: world }] })
	);
	const screen = await render(WorldManager, { world, actor });
	await expect.element(screen.getByText('1 awaiting review on the first page')).toBeVisible();
	await expect.element(screen.getByText('2 awaiting a reply')).toBeVisible();
	await expect.element(screen.getByText('Secret note')).not.toBeInTheDocument();
});

// A retry must not publish a second revision or erase fields in another panel.
it('retries only the owner’s original save with the same operation and revision', async () => {
	await page.viewport(1120, 800);
	const controlled = { ...settings, public: false, membersOnly: true };
	const changed = { ...details, description: 'First light' };
	const saved = { ...controlled, details: changed, revision: 'second' };

	const requests = replies(
		Response.json(controlled),
		Response.error(),
		Response.json(saved),
		Response.json(saved)
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const save = screen.getByRole('button', { name: 'Save changes' });
	await expect.element(save).toBeDisabled();
	await screen.getByRole('textbox', { name: 'About' }).fill('First light');
	await save.click();
	await screen.getByRole('button', { name: 'Retry save' }).click();
	await expect.element(screen.getByText('World saved.')).toBeVisible();
	await expect.element(save).toBeDisabled();
	expect(requests).toEqual([
		privateGet,
		{
			...privateOwner,
			action: 'save',
			revision: 'first',
			op: expect.any(String),
			details: changed
		},
		requests[1],
		privateGet
	]);
});

// A historical receipt must not replace a later edit or supply the revision for the next save.
it('shows the latest settings when another tab saved before a retry', async () => {
	await page.viewport(1120, 800);
	const controlled = { ...settings, public: false, membersOnly: true };
	const newer = { ...details, description: 'Second light' };

	const requests = replies(
		Response.json(controlled),
		Response.error(),
		Response.json({
			...controlled,
			revision: 'second',
			details: { ...details, description: 'First light' }
		}),
		Response.json({ ...controlled, revision: 'third', details: newer }),
		Response.json({ ...controlled, revision: 'fourth', details: { ...newer, displayName: 'Port' } })
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const save = screen.getByRole('button', { name: 'Save changes' });
	const about = screen.getByRole('textbox', { name: 'About' });
	await about.fill('First light');
	await save.click();
	await screen.getByRole('button', { name: 'Retry save' }).click();
	await expect.element(about).toHaveValue('Second light');
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByText('World saved.')).not.toBeInTheDocument();
	await screen.getByRole('textbox', { name: 'Name', exact: true }).fill('Port');
	await save.click();
	await expect.element(screen.getByText('World saved.')).toBeVisible();
	expect(requests.at(-1)).toMatchObject({
		action: 'save',
		revision: 'third',
		details: { ...newer, displayName: 'Port' }
	});
});

// Stale settings must not be retried under a fresh revision or discarded during an account switch.
it('keeps unsaved text after conflict and asks before switching accounts', async () => {
	await page.viewport(1120, 800);

	const requests = replies(
		Response.json(privateWorld),
		Response.json({ error: 'Conflict' }, { status: 409 }),
		Response.json(privateWorld)
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	await expect
		.element(screen.getByRole('button', { name: /Recruiting|Locations|Story arcs|Announcement/ }))
		.not.toBeInTheDocument();
	const about = screen.getByRole('textbox', { name: 'About' });
	await about.fill('Private description');
	const save = screen.getByRole('button', { name: 'Save changes' });
	await save.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(about).toHaveValue('Private description');
	await expect.element(save).toBeDisabled();
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await screen.getByRole('button', { name: 'Reload settings' }).click();
	expect(requests).toHaveLength(2);
	// A stale-account signal while hidden must override the ordinary tab resume.
	const visible = leaveTab();
	window.dispatchEvent(new Event('motet:stale-account'));
	visible();
	await expect.element(about).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	screen.component.resume();
	await expect.element(about).toHaveValue('Private description');
	await expect.element(save).toBeDisabled();
	expect(requests.slice(2)).toEqual([privateGet]);
});

// A missing grant is not the same as a denied role. Neither may expose the editor.
it('offers renewal only for the missing management grant', async () => {
	const requests = replies(
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 }),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const first = await render(WorldManager, { world, actor });
	await expect.element(first.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await first.unmount();
	const denied = await render(WorldManager, { world, actor });
	await expect.element(denied.getByRole('alert')).toBeVisible();
	await expect
		.element(denied.getByRole('button', { name: 'Update permissions' }))
		.not.toBeInTheDocument();
	await expect.element(denied.getByRole('textbox')).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
});

const privateWorld = { ...settings, public: false, membersOnly: true };

function leaveTab() {
	const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
	document.dispatchEvent(new Event('visibilitychange'));

	return () => {
		hidden.mockRestore();
		document.dispatchEvent(new Event('visibilitychange'));
	};
}

// A CSS-only lock can leave a modal, frame and preview readable after the owner's grant is revoked.
it('removes private Theme Creator immediately and never restores the preview after denial', async () => {
	await page.viewport(1120, 800);
	// Keep the real dialog and frame, without navigating to a separate app.
	vi.spyOn(HTMLIFrameElement.prototype, 'src', 'set').mockImplementation(() => undefined);

	const requests = replies(
		Response.json(privateWorld),
		Response.json({ error: 'Forbidden' }, { status: 403 })
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	await screen.getByRole('button', { name: 'Theme', exact: true }).click();
	await screen.getByRole('radio', { name: 'Fantasy' }).click();
	await screen.getByRole('button', { name: 'Open Theme Creator' }).click();
	const dialog = screen.getByRole('dialog', { name: 'Theme Creator' }).element();
	expect(dialog.querySelector('iframe')).not.toBeNull();
	const resume = leaveTab();
	expect(dialog.isConnected).toBe(false);
	expect(screen.container.querySelector('iframe, form')).toBeNull();
	expect(screen.container.textContent).not.toContain(details.displayName);
	resume();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	expect(screen.container.querySelector('iframe, form')).toBeNull();
	expect(requests).toEqual([privateGet, privateGet]);
});

// A failed refresh must neither expose nor discard a draft. Rebasing it could overwrite another tab's changes.
it('keeps unsaved owner text concealed until a successful recheck and blocks a stale save', async () => {
	await page.viewport(1120, 800);

	const requests = replies(
		Response.json(privateWorld),
		Response.error(),
		Response.json({ ...privateWorld, revision: 'newer' })
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const about = screen.getByRole('textbox', { name: 'About' });
	await about.fill('Secret harbour');
	const resume = leaveTab();
	expect(screen.container.querySelector('textarea')).toBeNull();
	resume();
	const check = screen.getByRole('button', { name: 'Check owner access' });
	await expect.element(check).toBeVisible();
	expect(screen.container.querySelector('textarea')).toBeNull();
	await check.click();
	await expect.element(about).toHaveValue('Secret harbour');
	await expect.element(screen.getByRole('button', { name: 'Save changes' })).toBeDisabled();
	await expect.element(screen.getByRole('button', { name: 'Reload settings' })).toBeVisible();
	expect(requests).toEqual([privateGet, privateGet, privateGet]);
});

// A save can commit before the tab hides. Neither a late response nor a new grant permits another write.
it.each([
	{ membersOnly: true, initial: privateWorld, get: privateGet },
	{ membersOnly: false, initial: settings, get: { world, actor, action: 'get' } }
])(
	'requires an explicit identical retry after hiding a save (members only: $membersOnly)',
	async ({ membersOnly, initial, get }) => {
		await page.viewport(membersOnly ? 1120 : 390, 800);
		replies(Response.json(initial));
		const screen = await render(WorldManager, { world, actor, membersOnly });
		const panel = screen.getByRole('button', { name: 'About and rules' });

		if (!membersOnly) await panel.click();
		const about = screen.getByRole('textbox', { name: 'About' });
		const changed = { ...details, description: 'First light' };
		await about.fill(changed.description);
		const pending = Promise.withResolvers<Response>();

		const sent = vi.fn<(url: string, init: RequestInit) => Promise<Response>>(
			() => pending.promise
		);

		vi.stubGlobal('fetch', sent);
		await screen.getByRole('button', { name: 'Save changes' }).click();
		expect(screen.component.isBusy()).toBe(true);
		const write = sent.mock.calls[0][1];
		const original = await new Request(location.href, write).json();

		// Returning to Manage switches to the overview, which hides on a tab change.
		if (!membersOnly) await screen.getByRole('button', { name: 'Manage', exact: true }).click();
		const resume = leaveTab();
		expect(write.signal?.aborted).toBe(true);
		const saved = { ...initial, revision: 'second', details: changed };
		const requests = replies(Response.json(saved), Response.json(saved), Response.json(saved));
		resume();
		pending.resolve(Response.json(saved));
		const retry = screen.getByRole('button', { name: 'Retry save' });
		await expect.element(retry).toBeVisible();

		if (!membersOnly) await panel.click();
		await expect.element(about).toHaveValue(changed.description);
		expect(requests).toEqual([get]);
		await retry.click();
		await expect.element(screen.getByText('World saved.')).toBeVisible();
		expect(original).toMatchObject({
			...get,
			action: 'save',
			op: expect.any(String),
			revision: 'first',
			details: changed
		});
		expect(requests).toEqual([get, original, get]);
	}
);

// Shared cookie changes can fail a save before another tab signals. A visibility event is not a new grant.
it('rechecks account and owner after a refused private save before offering the exact retry', async () => {
	await page.viewport(1120, 800);
	const changed = { ...details, description: 'Only draft' };
	const saved = { ...privateWorld, revision: 'second', details: changed };

	const requests = replies(
		Response.json(privateWorld),
		Response.json({ error: 'AuthRequired' }, { status: 403 }),
		new Response(null, { status: 401 }),
		Response.json(privateWorld),
		Response.json(saved),
		Response.json(saved)
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const about = screen.getByRole('textbox', { name: 'About' });
	await about.fill(changed.description);
	const stale = vi.fn();
	window.addEventListener('motet:stale-account', stale);

	try {
		await screen.getByRole('button', { name: 'Save changes' }).click();
		await expect.poll(() => stale.mock.calls.length).toBe(1);
		expect(screen.container.querySelector('form')).toBeNull();
		screen.component.resume();
		await expect.poll(() => stale.mock.calls.length).toBe(2);
		const visible = leaveTab();
		visible();
		await expect.element(about).not.toBeInTheDocument();
		expect(requests).toHaveLength(3);
	} finally {
		window.removeEventListener('motet:stale-account', stale);
	}

	screen.component.resume();
	await expect.element(about).toHaveValue(changed.description);
	const original = requests[1];
	expect(original).toMatchObject({
		...privateOwner,
		action: 'save',
		op: expect.any(String),
		details: changed
	});
	expect(requests).toEqual([privateGet, original, privateGet, privateGet]);
	await screen.getByRole('button', { name: 'Retry save' }).click();
	await expect.element(screen.getByText('World saved.')).toBeVisible();
	expect(requests).toEqual([privateGet, original, privateGet, privateGet, original, privateGet]);
});

// Rebuilding a private table from the form could trim untouched rules or restore the classic sheet.
it('keeps the original table settings when saving a members-only theme', async () => {
	await page.viewport(1120, 800);
	const config = { rules: '  Ask first.  ', never: ['Fire'], sheetFields: [] };
	const previous = { ...details, description: 'After the storm', config };
	const themed = { ...previous, config: { ...config, theme: { preset: 'vellum' } } };

	const requests = replies(
		Response.json({ ...privateWorld, details: previous }),
		Response.json({ ...privateWorld, details: previous }),
		Response.json({ ...privateWorld, revision: 'second', details: themed })
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const save = screen.getByRole('button', { name: 'Save changes' });
	await screen.getByRole('button', { name: 'Theme', exact: true }).click();
	await screen.getByRole('radio', { name: 'Fantasy' }).click();
	const resume = leaveTab();
	resume();
	await expect.element(screen.getByRole('radio', { name: 'Fantasy' })).toBeChecked();
	await save.click();
	await expect.element(screen.getByText('World saved.')).toBeVisible();
	expect(requests.at(-1)).toEqual({
		...privateOwner,
		action: 'save',
		op: expect.any(String),
		revision: 'first',
		details: themed
	});
});

// A legacy World can have no configuration. A denied save must clear even a guarded draft.
it('guards the first private theme but removes the preview when the owner loses access', async () => {
	await page.viewport(1120, 800);
	const old = { displayName: 'Quay', joinPolicy: 'invite' };

	const requests = replies(
		Response.json({ ...privateWorld, details: old }),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	await screen.getByRole('button', { name: 'Theme', exact: true }).click();
	await screen.getByRole('radio', { name: 'Fantasy' }).click();
	const title = screen.getByRole('heading', { name: /Quay/i });
	await expect.element(title).toBeVisible();
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await screen.getByRole('button', { name: 'Save changes' }).click();
	await expect.element(screen.getByRole('button', { name: 'Update permissions' })).toBeVisible();
	await expect.element(title).not.toBeInTheDocument();
	expect(requests[1]).toHaveProperty('details', {
		...old,
		config: { theme: { preset: 'vellum' } }
	});
});

// A stale audience check must neither render private settings on a public page nor enable publication here.
it('rejects settings for the other audience before opening the editor', async () => {
	const requests = replies(Response.json(privateWorld), Response.json(settings));

	for (const membersOnly of [false, true]) {
		const screen = await render(WorldManager, { world, actor, membersOnly });
		await expect.element(screen.getByRole('alert')).toBeVisible();
		await expect
			.element(screen.getByRole('navigation', { name: 'Manage' }))
			.not.toBeInTheDocument();
		await screen.unmount();
	}

	expect(requests).toHaveLength(2);
});

const roles = {
	id: 'roles',
	label: 'Team',
	kind: 'choice',
	options: ['Sailor', 'Bard'],
	required: true,
	multiple: true
};

const questions = [
	{ id: 'pace', kind: 'short', label: 'Pace', required: true },
	{ id: 'name', kind: 'short', label: 'Character name', required: true },
	{ id: 'pitch', kind: 'long', label: 'Pitch', required: false, limit: 300 }
];

// A cloned question must not share its label with the original or follow its position on reorder.
it('keeps the selected answer and pitch when reordering and renaming a new sheet field', async () => {
	await page.viewport(390, 844);
	const story = { id: 'story', label: 'Story', kind: 'long', limit: 299, required: false };

	const config = {
		...details.config,
		recruiting: { fields: [...questions, roles] },
		sheetFields: [story]
	};

	const requests = replies(
		Response.json({ ...settings, details: { ...details, joinPolicy: 'approval', config } }),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Character sheet').click();
	const team = screen.getByRole('combobox', { name: 'Copy Team to' });
	const pitch = screen.getByRole('combobox', { name: 'Copy Pitch to' });
	await expect.element(pitch).toHaveValue('summary');
	await expect.element(pitch.getByRole('option', { name: /Story/ })).toBeDisabled();
	await team.selectOptions(team.getByRole('option', { name: 'New sheet field' }));
	await screen.getByRole('button', { name: /Team/ }).click();
	await screen.getByRole('textbox', { name: 'Field label' }).fill(' Crew ');
	await button('Move up').click();
	await button('Preview fields').click();
	const preview = screen.getByRole('group', { name: 'Custom fields' });
	await expect.element(preview).toHaveTextContent(/Crew.*Sailor.*Bard.*Story/);
	const id = team.getByRole('option', { name: 'Crew' }).element().getAttribute('value');
	expect(id).toBeTruthy();
	await expect.element(team).toHaveValue(id);
	await button('Save changes').click();
	await expect.element(button('Retry save')).toBeVisible();
	expect(requests[1]).toHaveProperty('details.config', {
		...config,
		sheetFields: [{ ...roles, id, label: 'Crew' }, story],
		sheetMappings: [
			{ question: 'pitch', target: 'summary' },
			{ question: 'roles', target: id }
		]
	});
});

// An incompatible form change must not silently drop a linked answer. Omitting [] would re-enable pitch.
it('blocks a narrower destination and forgets a removed question without restoring a disabled pitch', async () => {
	await page.viewport(390, 844);
	const crew = { ...roles, id: 'crew' };

	const config = {
		...details.config,
		recruiting: { fields: [...questions, roles] },
		sheetFields: [crew],
		sheetMappings: [{ question: 'roles', target: 'crew' }]
	};

	const requests = replies(
		Response.json({ ...settings, details: { ...details, joinPolicy: 'approval', config } }),
		Response.error()
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Recruiting').click();
	await screen.getByRole('button', { name: /Team/ }).click();
	await screen.getByRole('textbox', { name: 'Option 2' }).fill('Painter');
	await button('Save changes').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Character sheet.*Team/);
	expect(requests).toHaveLength(1);
	await button('Remove field').click();
	await button('Manage').click();
	await button('Character sheet').click();
	await expect.element(screen.getByRole('combobox', { name: 'Copy Pitch to' })).toHaveValue('');
	await button('Save changes').click();
	await expect.element(button('Retry save')).toBeVisible();
	expect(requests[1]).toHaveProperty('details.config', {
		...config,
		recruiting: { fields: questions },
		sheetMappings: []
	});
});

// Owners can opt out of every classic field without publishing an application form or saving invalid choices.
it('keeps a minimal members-only sheet distinct from a classic one', async () => {
	await page.viewport(1120, 800);
	const requests = replies(Response.json(privateWorld), Response.error());

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Character sheet').click();
	await screen.getByRole('radio', { name: /Custom/ }).click();
	await button('Add a field').click();
	await screen.getByRole('textbox', { name: 'Field label' }).fill('Crew');
	await button('Choice').click();
	await screen.getByRole('textbox', { name: 'Option 1' }).fill('Bard');
	await screen.getByRole('textbox', { name: 'Option 2' }).fill(' bard ');
	await button('Save changes').click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent(/Crew.*distinct/);
	expect(requests).toHaveLength(1);
	await button('Remove field').click();
	await button('Save changes').click();
	await expect.element(button('Retry save')).toBeVisible();
	expect(requests[1]).toHaveProperty('details.config', { ...details.config, sheetFields: [] });
});

const archived = {
	...privateWorld,
	revision: 'archived',
	details: { ...details, config: { ...details.config, archived: true } }
};

// A settings edit must neither disappear into an archive nor be published by a status change.
it('keeps unsaved rules across panels and requires explicit confirmation to archive and reopen', async () => {
	await page.viewport(1120, 800);
	const reopened = { ...privateWorld, revision: 'reopened' };

	const requests = replies(
		Response.json(privateWorld),
		Response.json(archived),
		Response.json(archived),
		Response.json(reopened),
		Response.json(reopened)
	);

	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	const rules = screen.getByRole('textbox', { name: 'Table rules' });
	await rules.fill('Ask first.');
	await button('Archive World').click();
	await expect.element(button('Archive')).toBeDisabled();
	await button('About and rules').click();
	await expect.element(rules).toHaveValue('Ask first.');
	await rules.fill(details.config.rules);
	await button('Archive World').click();
	await button('Archive').click();
	await button('Cancel').click();
	expect(requests).toHaveLength(1);
	await button('Archive').click();
	await button('Confirm archive').click();
	await button('About and rules').click();
	await expect.element(screen.getByText(details.config.rules)).toBeVisible();
	await expect.element(rules).not.toBeInTheDocument();
	await button('Reopen World').click();
	await button('Reopen').click();
	await button('Confirm reopen').click();
	await button('About and rules').click();
	await expect.element(rules).toBeEnabled();

	expect(requests).toEqual([
		privateGet,
		{ ...privateOwner, action: 'archive', revision: 'first', op: expect.any(String) },
		privateGet,
		{ ...privateOwner, action: 'reopen', revision: 'archived', op: expect.any(String) },
		privateGet
	]);
});

// A committed change can lose either reply. A later reopen must win over the archive receipt.
it('retries the same public archive without replaying it over a newer revision', async () => {
	await page.viewport(390, 844);
	const saved = { ...archived, public: true, membersOnly: false };

	const requests = replies(
		Response.json(settings),
		Response.error(),
		Response.json(saved),
		Response.error(),
		Response.json(saved),
		Response.json({ ...settings, revision: 'later' }),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(WorldManager, { world, actor });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Archive World').click();
	await button('Archive').click();
	await button('Confirm archive').click();
	await expect.element(button('Retry archive')).toBeVisible();
	await expect.element(button('Archive')).toBeDisabled();
	vi.stubGlobal('confirm', () => false);
	expect(window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))).toBe(
		false
	);
	await button('Retry archive').click();
	await button('Retry archive').click();
	await expect.element(button('Archive')).toBeEnabled();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await button('Archive').click();
	await button('Confirm archive').click();
	await expect.element(button('Reload settings')).toBeVisible();
	await expect.element(button('Archive')).toBeDisabled();
	await expect.element(button('Retry archive')).not.toBeInTheDocument();

	const get = { world, actor, action: 'get' };
	expect(requests).toEqual([
		get,
		{ world, actor, action: 'archive', revision: 'first', op: expect.any(String) },
		requests[1],
		get,
		requests[1],
		get,
		{ world, actor, action: 'archive', revision: 'later', op: expect.any(String) }
	]);
});

// A World with a private profile and public play cannot signal the archive to public readers.
it('keeps legacy settings editable without offering to archive a mixed audience', async () => {
	await page.viewport(1120, 800);
	replies(Response.json({ ...settings, public: false }));
	const screen = await render(WorldManager, { world, actor });
	await expect.element(screen.getByRole('textbox', { name: 'Table rules' })).toBeEnabled();
	await expect
		.element(screen.getByRole('button', { name: 'Character sheet' }))
		.not.toBeInTheDocument();
	await expect
		.element(screen.getByRole('button', { name: 'Archive World' }))
		.not.toBeInTheDocument();
});

// A dropped reply is not permission to keep the previous owner's private settings in the document.
it('clears private settings and offers renewal instead of a fresh reopen when the grant expires', async () => {
	await page.viewport(1120, 800);
	replies(
		Response.json(archived),
		Response.json(privateWorld),
		Response.json({ error: 'OAuthSessionRequired' }, { status: 403 })
	);
	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Reopen World').click();
	await button('Reopen').click();
	await button('Confirm reopen').click();
	await expect.element(button('Update permissions')).toBeVisible();
	await expect.element(screen.getByRole('navigation', { name: 'Manage' })).not.toBeInTheDocument();
	await expect.element(button('Retry reopen')).not.toBeInTheDocument();
});

// A reply racing an account change cannot put the old owner's private rules or actions back.
it('aborts the private archive check on deliberate sign-out and forgets the pending operation', async () => {
	await page.viewport(1120, 800);
	replies(Response.json(privateWorld));
	const screen = await render(WorldManager, { world, actor, membersOnly: true });
	const button = (name: string) => screen.getByRole('button', { name, exact: true });
	await button('Archive World').click();
	await button('Archive').click();
	const check = Promise.withResolvers<Response>();
	let signal: AbortSignal | null | undefined;
	vi.stubGlobal(
		'fetch',
		vi
			.fn((_url: string, init: RequestInit) => {
				signal = init.signal;

				return check.promise;
			})
			.mockResolvedValueOnce(Response.json(archived))
	);
	await button('Confirm archive').click();
	await expect.poll(() => signal?.aborted).toBe(false);
	const nav = screen.getByRole('navigation', { name: 'Manage' }).element();
	window.dispatchEvent(new Event('motet:leaving-account'));
	expect(signal?.aborted).toBe(true);
	expect(nav.isConnected).toBe(false);
	check.resolve(Response.json(archived));
	await expect.element(button('Reload')).toBeVisible();
	await expect.element(button('Reopen World')).not.toBeInTheDocument();
	await expect.element(button('Retry archive')).not.toBeInTheDocument();
});
