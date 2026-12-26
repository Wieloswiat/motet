import { page } from '$app/state';
import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import Applications from '#lib/world-management/Applications.svelte';

const world = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const actor = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';

const fields = [
	{ id: 'pace', kind: 'short', label: 'Posting pace', required: true },
	{ id: 'name', kind: 'short', label: 'Character name', required: true }
];

const status = {
	world,
	revision: 'form',
	joinPolicy: 'approval',
	closed: false,
	member: false,
	details: { displayName: 'Reach', joinPolicy: 'approval', config: { recruiting: { fields } } },
	applications: []
};

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
});

// A picker that starts OAuth as soon as the read fails would unload private, unsent answers.
it('preserves application answers when a public card lookup needs a fresh grant', async () => {
	vi.spyOn(page, 'data', 'get').mockReturnValue({ world: { did: world } });
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
		requests.push(new Request(new URL(input, location.origin), init));

		if (input.endsWith('.applications')) return Response.json(status);

		return Response.json({ error: 'OAuthSessionRequired' }, { status: 403 });
	});
	const screen = await render(Applications, { actor, world, player: 'sailor.example' });
	await screen.getByRole('checkbox').click();
	const pace = screen.getByRole('textbox', { name: 'Posting pace' });
	await pace.fill('Weekends only');
	await screen.getByRole('button', { name: 'Character', exact: true }).click();
	await screen.getByRole('button', { name: /Copy name/ }).click();
	const directory = screen.getByRole('link', { name: 'World characters' });
	await expect.element(directory).toHaveAttribute('target', '_blank');
	await expect
		.element(directory)
		.toHaveAttribute('href', `/w/${encodeURIComponent(world)}/characters`);
	await expect
		.element(screen.getByRole('button', { name: 'Update permissions' }))
		.not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	window.dispatchEvent(new Event('motet:stale-account'));
	await screen.getByRole('button', { name: 'Check application access' }).click();
	await screen.getByRole('button', { name: 'Back', exact: true }).click();
	await expect.element(pace).toHaveValue('Weekends only');
	expect(requests).toHaveLength(3);
	expect(await requests[2].json()).toEqual({ actor, world, action: 'status' });
});
