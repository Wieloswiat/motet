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

afterEach(() => {
	vi.unstubAllGlobals();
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

	const screen = await render(WorldManager, { world, actor });
	const save = screen.getByRole('button', { name: 'Save changes' });
	await expect.element(save).toBeDisabled();
	await screen.getByRole('textbox', { name: 'About' }).fill('First light');
	await save.click();
	await screen.getByRole('button', { name: 'Retry save' }).click();
	await expect.element(screen.getByText('World saved.')).toBeVisible();
	await expect.element(save).toBeDisabled();
	expect(requests).toEqual([
		{ world, actor, action: 'get' },
		{ world, actor, action: 'save', revision: 'first', op: expect.any(String), details: changed },
		requests[1],
		{ world, actor, action: 'get' }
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

	const screen = await render(WorldManager, { world, actor });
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
		Response.json({ ...settings, public: false, membersOnly: true }),
		Response.json({ error: 'Conflict' }, { status: 409 })
	);

	const screen = await render(WorldManager, { world, actor });
	await expect.element(screen.getByRole('button', { name: /Recruiting/ })).not.toBeInTheDocument();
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
	// Once another tab actually changes accounts, private text cannot stay behind the lock.
	window.dispatchEvent(new Event('motet:stale-account'));
	await expect.element(about).not.toBeInTheDocument();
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
