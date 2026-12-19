import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../../test/member-requests.js';
import MemberSceneOpen from '#lib/member-play/MemberSceneOpen.svelte';
import MemberPage from './+page.svelte';
import type { PageProps } from './$types';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const label = 'Follow the river';
const choice = 'f'.repeat(64);
const title = 'A private title';

const props: PageProps = {
	params: {},
	form: null,
	data: {
		session: { did: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb', handle: 'member.example.test' },
		memberPlay: 'available',
		pending: null,
		postingAvailable: false
	}
};

afterEach(() => {
	vi.unstubAllGlobals();
});

// A default label copied from the title would expose it to every member before scene approval.
it.each(['', label])(
	'stages only an explicit directory label (%s), separate from the title',
	async (directoryLabel) => {
		const requests = replies(Response.json({ attempt: crypto.randomUUID() }));

		const screen = await render(MemberSceneOpen, { world, onrecheck: async () => {} });

		await screen.getByRole('button', { name: 'Open a scene' }).click();
		await screen.getByRole('textbox', { name: 'Scene title' }).fill(title);

		if (directoryLabel)
			await screen
				.getByRole('textbox', { name: 'Directory label (optional)' })
				.fill(directoryLabel);

		await screen.getByRole('button', { name: 'Review scene' }).click();
		await expect.element(screen.getByRole('heading', { name: 'Review your scene' })).toBeVisible();
		const stage = { action: 'stage', world, title, cast: [] };

		expect(requests).toEqual([directoryLabel ? { ...stage, directoryLabel } : stage]);
	}
);

// Even one visible label among several scenes needs an explicit choice, not implicit consent or a read.
it('sends only the chosen opaque value and forgets the label when access is stale', async () => {
	const requests = replies(
		Response.json({ directory: 'multiple', choices: [{ label, choice, title }] }),
		Response.json({ error: 'NotFound' }, { status: 404 })
	);

	const screen = await render(MemberPage, props);
	const shared = screen.getByRole('region', { name: 'Shared scenes' });

	await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
	await screen.getByRole('button', { name: 'Check member access' }).click();
	await expect.element(shared).toBeVisible();
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	await expect.element(screen.getByText(choice)).not.toBeInTheDocument();
	expect(requests).toEqual([{ action: 'selectRoster', world }]);
	await shared.getByRole('button', { name: label }).click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(shared).not.toBeInTheDocument();
	await expect.element(screen.getByRole('button', { name: 'View scene' })).not.toBeInTheDocument();
	expect(requests).toEqual([
		{ action: 'selectRoster', world },
		{ action: 'selectLabel', world, choice }
	]);

	const saved = JSON.stringify([
		localStorage,
		sessionStorage,
		history.state,
		decodeURIComponent(location.href)
	]);

	for (const value of [world, label, choice]) {
		expect(saved).not.toContain(value);
	}
});
