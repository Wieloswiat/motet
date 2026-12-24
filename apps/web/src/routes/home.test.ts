import { render } from 'svelte/server';
import { expect, it } from 'vitest';
import { DEFAULT_PREFERENCES } from '#lib/motet/preferences.js';
import HomePage from './+page.svelte';

// Applying a World override only after mount flashes its cover before hydration.
it('renders a World without decoration on the first paint without changing other Worlds', () => {
	const did = 'did:plc:north';
	const world = { did, displayName: 'North', config: { theme: { preset: 'hollow' } } };

	function home(override: string, decoration: 'on' | 'off') {
		const data = {
			session: null,
			offerSignup: false,
			memberPlayEnabled: false,
			yours: null,
			discover: { worlds: [world] },
			reader: { ...DEFAULT_PREFERENCES, decoration },
			worldReaders: [{ did: override, hideDecoration: true }]
		};

		return render(HomePage, { props: { data } }).body;
	}

	const undecorated = home('did:plc:south', 'off');
	expect(undecorated).toContain(world.displayName);
	expect(home(did, 'on')).toBe(undecorated);
	expect(home('did:plc:south', 'on')).not.toBe(undecorated);
});
