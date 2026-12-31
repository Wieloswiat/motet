import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import '../../app.css';
import MemberOverview from './MemberOverview.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
});

// A fresh overview can contain only the name. Never merge it into the previous table’s details.
it('removes withdrawn rules, pace and content limits without sending members to a public page', async () => {
	const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	const details = { displayName: 'Harbour', joinPolicy: 'invite' };

	const shared = {
		...details,
		description: 'After the storm',
		config: {
			language: 'pl',
			pace: 'On Fridays',
			rules: 'Ask before quoting.',
			offScreen: ['Duels'],
			never: ['Shipwrecks'],
			tags: ['High seas']
		}
	};

	let visits = 0;

	const screen = await render(MemberOverview, {
		actor: 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb',
		world,
		details: shared,
		archived: false,
		owner: false,
		onplay: () => visits++
	});

	const facts = [
		'After the storm',
		'Polski',
		'On Fridays',
		'Ask before quoting.',
		'Duels',
		'Shipwrecks',
		'High seas'
	];

	for (const text of facts) await expect.element(screen.getByText(text)).toBeVisible();
	await expect.element(screen.getByRole('link')).not.toBeInTheDocument();
	await screen.rerender({ details, archived: true });

	for (const text of facts) await expect.element(screen.getByText(text)).not.toBeInTheDocument();
	expect(visits).toBe(0);
	await screen.getByRole('button', { name: 'Read scenes' }).click();
	expect(visits).toBe(1);
});

// A fresh overview can withdraw history access without changing the owner or archive flag.
it('offers old scenes only after conversion and drops the open list when access changes', async () => {
	const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
	const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';
	const title = 'Beyond the lighthouse';

	const calls = replies(
		Response.json({
			revision: 'now',
			blocked: [],
			muted: [],
			words: [],
			content: 'warn',
			spoilers: 'warn'
		}),
		Response.json({ actor, world, scenes: [{ scene: 'shore', title }], places: [] })
	);

	const screen = await render(MemberOverview, {
		actor,
		world,
		details: { displayName: 'Harbour', joinPolicy: 'invite' },
		owner: false,
		archived: true,
		onplay: vi.fn()
	});

	const browse = screen.getByRole('button', { name: 'Browse earlier scenes' });
	await expect.element(browse).not.toBeInTheDocument();
	await screen.rerender({ converted: true });
	await expect.element(browse).toBeVisible();
	expect(calls).toHaveLength(0);
	await browse.click();
	await expect.element(screen.getByRole('button', { name: title })).toBeVisible();
	await screen.rerender({ converted: false });
	await expect.element(screen.getByText(title)).not.toBeInTheDocument();
	await expect.element(browse).not.toBeInTheDocument();
});
