import { expect, it } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import MemberOverview from './MemberOverview.svelte';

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
