import { afterEach, expect, it, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import MemberWorlds from './MemberWorlds.svelte';

const actor = 'did:plc:reader';

const invited = {
	did: 'did:plc:midnight',
	displayName: 'Midnight Court',
	status: 'invited',
	membersOnly: true
};

function replies(...pages: (Response | Promise<Response>)[]) {
	const requests: Request[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		requests.push(new Request(new URL(url, location.origin), init));

		return pages.shift() ?? Response.error();
	});

	return requests;
}

afterEach(() => {
	vi.unstubAllGlobals();
});

// An empty page is not the end of the directory. A cursor must not travel to a second account.
it('reveals later invitations only on request and starts over for a new player', async () => {
	const requests = replies(
		Response.json({ worlds: [], cursor: 'next-page' }),
		Response.json({ worlds: [invited], cursor: 'another-page' }),
		Response.json({ worlds: [] })
	);

	const screen = await render(MemberWorlds, { actor, disabled: false, onselect: () => {} });
	const show = screen.getByRole('button', { name: 'Show my Worlds and invitations' });
	expect(requests).toHaveLength(0);
	await show.click();
	await screen.getByRole('button', { name: 'More Worlds' }).click();
	const row = screen.getByRole('button', { name: /Midnight Court.*Members only · Invitation/ });
	await expect.element(row).toBeVisible();
	const other = 'did:plc:other';
	await screen.rerender({ actor: other });
	await expect.element(row).not.toBeInTheDocument();
	expect(requests).toHaveLength(2);
	await show.click();
	expect(requests.map((request) => request.headers.get('X-Motet-Account'))).toEqual([
		actor,
		actor,
		other
	]);
	expect(await Promise.all(requests.map((request) => request.json()))).toEqual([
		{},
		{ cursor: 'next-page' },
		{}
	]);
});

// A cancelled reply arriving after a fresh check must not replace the current list.
it('drops cancelled invitations and erases current ones on pagehide', async () => {
	const late = Promise.withResolvers<Response>();
	const current = { ...invited, displayName: 'Dawn Watch', did: 'did:plc:dawn' };
	replies(late.promise, Response.json({ worlds: [current] }));
	const screen = await render(MemberWorlds, { actor, disabled: false, onselect: () => {} });
	const show = screen.getByRole('button', { name: 'Show my Worlds and invitations' });
	await show.click();
	await screen.getByRole('button', { name: 'Cancel' }).click();
	await show.click();
	late.resolve(Response.json({ worlds: [invited] }));
	await expect.element(screen.getByText('Dawn Watch')).toBeVisible();
	await expect.element(screen.getByText(invited.displayName)).not.toBeInTheDocument();
	window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }));
	expect(document.body.textContent).not.toContain('Dawn Watch');
});
