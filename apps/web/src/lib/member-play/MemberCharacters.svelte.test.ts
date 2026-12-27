import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { replies } from '../../../test/member-requests.js';
import MemberPage from '../../routes/play/continue/+page.svelte';

const actor = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const world = 'did:plc:bbbbbbbbbbbbbbbbbbbbbbbb';

afterEach(() => {
	vi.unstubAllGlobals();
});

// A proxy can strip the error body. A refused save must neither expose the
// previous player's sheet nor lose their only copy of an uncertain change.
it.each([
	{ status: 401, code: '', stale: true },
	{ status: 403, code: 'AuthRequired', stale: true },
	{ status: 403, code: '', stale: false },
	{ status: 404, code: '', stale: false }
])(
	'pauses a private sheet after $status $code until the same player regains access',
	async ({ status, code, stale }) => {
		const list = { world, actor, entries: [], sheetFields: [] };

		const requests = replies(
			Response.json({ status: 'member', membersOnly: true }),
			Response.json(list),
			code ? Response.json({ error: code }, { status }) : new Response(null, { status }),
			Response.json({ ...list, actor: 'did:plc:cccccccccccccccccccccccc' }),
			Response.json(list)
		);

		const screen = await render(MemberPage, {
			params: {},
			form: null,
			data: {
				canManageInvites: false,
				playerDomain: null,
				memberPlayEnabled: true,
				session: { did: actor, handle: 'reader.example.test' },
				memberPlay: 'available',
				pending: null,
				postingAvailable: false
			}
		});

		const button = (name: string) => screen.getByRole('button', { name, exact: true });
		await screen.getByRole('textbox', { name: 'World DID' }).fill(world);
		await button('Check invitations').click();
		await button('Characters').click();
		await button('New character').click();
		const name = screen.getByRole('textbox', { name: 'Name', exact: true });
		await name.fill('Birch');
		await button('Save character').click();
		const check = button('Check character access');
		await expect.element(check).toBeVisible();
		await expect.element(name).not.toBeInTheDocument();
		await expect.element(button('Retry same change')).not.toBeInTheDocument();

		if (stale) await expect.element(button('Reload')).toBeVisible();
		else await expect.element(button('Reload')).not.toBeInTheDocument();

		await check.click();
		await expect
			.element(screen.getByText('Couldn’t load characters. Check your World access and try again.'))
			.toBeVisible();
		await expect.element(name).not.toBeInTheDocument();
		await check.click();
		await expect.element(name).toHaveValue('Birch');
		await expect.element(button('Retry same change')).toBeEnabled();
		expect(requests.slice(3)).toEqual(Array(2).fill({ world, actor, action: 'list' }));
	}
);
