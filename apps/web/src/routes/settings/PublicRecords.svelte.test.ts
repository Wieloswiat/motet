import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import '../../app.css';
import YourData from './YourData.svelte';

const did = 'did:plc:reader';
const collection = 'at.motet.pilot.post';

const first = {
	uri: `at://${did}/${collection}/first`,
	cid: 'first-version',
	value: { $type: collection, body: 'At daybreak.' }
};

const second = {
	uri: `at://${did}/${collection}/second`,
	cid: 'second-version',
	value: { $type: collection, body: 'At nightfall.\n```\r\n![image](remote)', extension: 7 }
};

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

// Following every cursor, retaining a previous page or spreading the response would leak unrelated data.
it('downloads only this page, preserving extensions in JSON and keeping Markdown images inert', async () => {
	let active = did;
	const requests: string[] = [];
	vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
		if (url === '/oauth/accounts') return Response.json({ accounts: [{ did: active }] });

		if (new Headers(init.headers).get('X-Motet-Account') !== did || init.cache !== 'no-store')
			return new Response(null, { status: 401 });
		const cursor = new URL(url, location.origin).searchParams.get('cursor') ?? '';
		requests.push(cursor);

		return Response.json(
			cursor === 'next'
				? { records: [{ ...second, other: 'sensitive' }], cursor: 'last' }
				: { records: [first], cursor: 'next' }
		);
	});
	const screen = await render(YourData, { did });
	const create = vi.spyOn(URL, 'createObjectURL');
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);

	await screen.getByRole('button', { name: 'View public records' }).click();
	await expect.element(screen.getByText('At daybreak.')).toBeVisible();
	expect(requests).toEqual(['']);
	await screen.getByRole('button', { name: 'Next page' }).click();
	const json = screen.getByRole('button', { name: 'Download page as JSON' });
	await json.click();
	await screen.getByRole('button', { name: 'Markdown' }).click();
	await expect.element(json).toBeEnabled();
	const [data, text] = create.mock.calls.map(([blob]) => blob);

	if (!(data instanceof Blob) || !(text instanceof Blob)) throw new Error('Expected both files');
	expect(JSON.parse(await data.text())).toEqual({ collection, page: 2, records: [second] });
	const markdown = await text.text();
	expect(markdown).toContain('At nightfall.');
	expect(markdown).toContain('\n    ![image](remote)');
	expect(markdown).not.toContain('daybreak');
	expect(requests).toEqual(['', 'next']);
	active = 'did:plc:other';
	await json.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('account changed');
	await expect.element(json).not.toBeInTheDocument();
	expect(create).toHaveBeenCalledTimes(2);
});

// A stale checkbox or a receipt for a different version must not authorize or confirm deletion.
it('requires fresh review after cancellation and an uncertain result and removes only the reviewed version', async () => {
	await page.viewport(375, 812);
	const writes: string[] = [];
	vi.stubGlobal('fetch', async (_url: string, init: RequestInit) => {
		if (init.method !== 'POST') return Response.json({ records: [first, second] });

		if (new Headers(init.headers).get('X-Motet-Account') !== did)
			return new Response(null, { status: 401 });
		writes.push(String(init.body));

		return Response.json({ uri: first.uri, cid: writes.length === 1 ? 'different' : first.cid });
	});
	const screen = await render(YourData, { did });
	const review = screen.getByRole('button', { name: 'Review record 1' });
	const dialog = screen.getByRole('dialog');
	const understand = dialog.getByRole('checkbox');
	const remove = dialog.getByRole('button', { name: 'Delete permanently' });
	await screen.getByRole('button', { name: 'View public records' }).click();
	await screen.getByRole('button', { name: 'Review record 2' }).click();
	await understand.click();
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await review.click();
	await expect.element(dialog).toHaveTextContent(first.cid);
	await expect.element(remove).toBeDisabled();
	expect(writes).toHaveLength(0);
	await understand.click();
	await remove.click();
	await expect.element(screen.getByRole('alert')).toHaveTextContent('Could not confirm deletion');
	await expect.element(review).not.toBeInTheDocument();
	expect(writes).toHaveLength(1);
	await screen.getByRole('button', { name: 'Refresh page' }).click();
	await review.click();
	await expect.element(remove).toBeDisabled();
	await understand.click();
	await remove.click();
	const records = screen.getByRole('region', { name: 'Public Motet records' });
	await expect.element(records).toHaveTextContent('no longer has this record');
	await expect.element(records).not.toHaveTextContent('At daybreak.');
	await expect.element(records).toHaveTextContent('At nightfall.');
	const reference = { uri: first.uri, cid: first.cid };
	expect(writes.map((body) => JSON.parse(body))).toEqual([reference, reference]);
	expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(innerWidth);
});

// A suspended document must lose the record and confirmation controls, not just close the modal.
it('clears a pending review on departure and refuses a page containing another account’s record', async () => {
	let records = [first];
	vi.stubGlobal('fetch', async () => Response.json({ records }));
	const screen = await render(YourData, { did });
	const view = screen.getByRole('button', { name: 'View public records' });
	await view.click();
	await screen.getByRole('button', { name: 'Review record 1' }).click();
	await screen.getByRole('checkbox').click();
	window.dispatchEvent(new Event('pagehide'));
	await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
	await expect.element(screen.getByText('At daybreak.')).not.toBeInTheDocument();
	records = [first, { ...second, uri: second.uri.replace(did, `${did}2`) }];
	await view.click();
	await expect.element(screen.getByRole('alert')).toBeVisible();
	await expect.element(screen.getByRole('button', { name: 'Markdown' })).not.toBeInTheDocument();
});
